//! Background Job Worker Binary
//!
//! A separate long-running process that polls the `background_jobs` table for PENDING jobs,
//! executes them, and updates their status. Shares `lib.rs` with the API server — zero code
//! duplication for models, services, repositories, and types.
//!
//! ## Features
//!
//! - **Startup recovery**: Marks stale RUNNING jobs as FAILED
//! - **Poll loop**: Checks for PENDING jobs every N seconds (configurable via `WORKER_POLL_INTERVAL_SECS`)
//! - **Prompt imports**: A queued bank import starts within a couple of seconds, not at the next poll
//! - **One-per-type concurrency**: Multiple job types can run simultaneously, but only one job per type
//! - **Daily cleanup**: Deletes terminal jobs older than 1 year at 00:00 UTC
//! - **Job dispatch**: Routes jobs to the appropriate service by `job_type`
//! - **Daily prices**: Queues a price refresh for users with accounts valued by units, from 06:00 UTC
//! - **Schedule checking**: Triggers due schedules by creating background jobs
//! - **Health endpoint**: Lightweight HTTP server on `WORKER_HEALTH_PORT` (default 13154) for container health checks

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::Arc;

use axum::{Router, extract::State, routing::get};
use chrono::{Duration, Utc};
use diesel::PgConnection;
use diesel::r2d2::{self, ConnectionManager};
use diesel_migrations::{EmbeddedMigrations, MigrationHarness, embed_migrations};
use tokio::sync::RwLock;
use tracing_subscriber::EnvFilter;

use master_of_coin_backend::DbPool;
use master_of_coin_backend::models::bulk_sync::BulkSyncRequest;
use master_of_coin_backend::models::drift_detection::DriftDetectionRequest;
use master_of_coin_backend::repositories::background_job::BackgroundJobRepository;
use master_of_coin_backend::repositories::schedule::ScheduleRepository;
use master_of_coin_backend::services::bank_provider::{
    self as bank_provider_registry, BankProvider,
};
use master_of_coin_backend::services::exchange_rate_service::{
    ExchangeRateProvider, LiveExchangeRateProvider,
};
use master_of_coin_backend::services::external_writes::ConfirmedWrites;
use master_of_coin_backend::services::external_writes::guard::GuardedProvider;
use master_of_coin_backend::services::http_clients::{ProviderClients, build_client};
use master_of_coin_backend::services::investment_provider::{
    InvestmentProvider, all_investment_providers,
};
use master_of_coin_backend::services::price_service::{self, PriceService};
use master_of_coin_backend::services::price_source::all_price_sources;
use master_of_coin_backend::services::split_provider::{SplitProvider, all_providers};
use master_of_coin_backend::services::split_sync_service::SplitSyncService;
use master_of_coin_backend::services::{
    bank_import_service, bank_sync_service, bulk_sync_service, drift_detection_service,
    portfolio_sync_service, schedule_service, trash_purge_service,
    zerodha::{Kite, ZerodhaService},
};
use master_of_coin_backend::types::{
    BankProviderType, InvestmentProviderType, JobType, SplitProviderType,
};
use master_of_coin_backend::utils::cron::compute_next_run_after;

pub const MIGRATIONS: EmbeddedMigrations = embed_migrations!("migrations");

/// Default poll interval in seconds
const DEFAULT_POLL_INTERVAL_SECS: u64 = 30;

/// How often a waiting worker looks for a queued bank import, or for the splits of a file
/// import. Somebody is watching it in the app, so it does not wait out the whole poll
/// interval.
const IMPORT_CHECK_SECS: u64 = 2;

/// Default health check server port
const DEFAULT_HEALTH_PORT: u16 = 13154;

#[tokio::main]
async fn main() {
    // Load environment variables from .env file if present
    dotenvy::dotenv().ok();

    // 1. Initialize logging with environment filter
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    tracing::info!("⚙️  Worker starting...");

    // 2. Load configuration from environment
    let config = master_of_coin_backend::Config::from_env().expect("Failed to load configuration");

    tracing::info!("Configuration loaded for worker");

    // 3. Create database connection pool
    let database_url = &config.database.url;
    let manager = ConnectionManager::<PgConnection>::new(database_url);
    let pool = r2d2::Pool::builder()
        .max_size(config.database.max_connections)
        .build(manager)
        .expect("Failed to create database pool");

    tracing::info!(
        "Database pool created with max {} connections",
        config.database.max_connections
    );

    // 4. Run pending migrations
    {
        let mut conn = pool.get().expect("Failed to get database connection");
        conn.run_pending_migrations(MIGRATIONS)
            .expect("Failed to run database migrations");
        tracing::info!("✅ Database migrations completed successfully");
    }

    // 5. Initialize split providers on clients shared by the whole worker
    let provider_clients = ProviderClients::build();
    let split_providers = init_split_providers(&provider_clients);
    tracing::info!("Initialized {} split provider(s)", split_providers.len());

    // 6. Initialize investment providers
    let investment_providers = all_investment_providers(&provider_clients);
    tracing::info!(
        "Initialized {} investment provider(s)",
        investment_providers.len()
    );

    // 7. Initialize bank providers
    let bank_providers = bank_provider_registry::all_bank_providers(&provider_clients);
    tracing::info!("Initialized {} bank provider(s)", bank_providers.len());

    // 8. Initialize SplitSyncService for bulk sync jobs
    let sync_service = SplitSyncService::with_providers(pool.clone(), split_providers.clone());
    tracing::info!("SplitSyncService initialized for bulk sync jobs");

    // Market prices, and the exchange rates they are converted with. Without a rate key the
    // prices still refresh, and holdings keep the rate they have.
    let rates = if std::env::var("EXCHANGE_RATE_API_KEY").is_ok_and(|key| !key.is_empty()) {
        LiveExchangeRateProvider::new(build_client())
            .ok()
            .map(|rates| Arc::new(rates) as Arc<dyn ExchangeRateProvider>)
    } else {
        tracing::warn!("EXCHANGE_RATE_API_KEY is not set: price refreshes keep the old rates");
        None
    };
    let price_service = PriceService::new(
        pool.clone(),
        Arc::new(all_price_sources(&provider_clients)),
        rates,
    );
    let zerodha = ZerodhaService::new(
        pool.clone(),
        Arc::new(Kite::new(provider_clients.zerodha.clone())),
        price_service.clone(),
    );

    // 8. Read poll interval from environment
    let poll_interval_secs: u64 = std::env::var("WORKER_POLL_INTERVAL_SECS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_POLL_INTERVAL_SECS);

    tracing::info!("Poll interval: {} seconds", poll_interval_secs);

    // 9. Startup recovery: mark stale RUNNING jobs as FAILED
    startup_recovery(&pool);

    // 10. Startup cleanup: delete terminal jobs older than 1 year
    run_cleanup(&pool);

    // 11. Start health check server and poll loop concurrently
    let health_pool = pool.clone();
    tokio::select! {
        _ = run_health_server(health_pool) => {
            tracing::error!("Health check server exited unexpectedly");
        }
        _ = run_poll_loop(pool, split_providers, investment_providers, bank_providers, sync_service, price_service, zerodha, poll_interval_secs) => {
            tracing::error!("Poll loop exited unexpectedly");
        }
    }
}

/// Lightweight HTTP health check server for container health monitoring.
///
/// Exposes `GET /health` which verifies the worker process is alive and can
/// reach the database. Listens on `WORKER_HEALTH_PORT` (default: 13154).
async fn run_health_server(pool: DbPool) {
    let health_port: u16 = std::env::var("WORKER_HEALTH_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_HEALTH_PORT);

    let app = Router::new()
        .route("/health", get(health_handler))
        .with_state(pool);

    let addr = SocketAddr::from(([0, 0, 0, 0], health_port));
    tracing::info!("🩺 Health check server listening on {}", addr);

    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .expect("Failed to bind health check port");

    if let Err(e) = axum::serve(listener, app).await {
        tracing::error!("Health check server error: {}", e);
    }
}

/// Health check handler — verifies the worker can obtain a DB connection.
///
/// Returns 200 OK with `{"status": "healthy"}` if the DB pool is reachable,
/// or 503 Service Unavailable with `{"status": "unhealthy", "error": "..."}` otherwise.
async fn health_handler(
    State(pool): State<DbPool>,
) -> (axum::http::StatusCode, axum::Json<serde_json::Value>) {
    match pool.get() {
        Ok(_conn) => (
            axum::http::StatusCode::OK,
            axum::Json(serde_json::json!({
                "status": "healthy",
                "service": "worker"
            })),
        ),
        Err(e) => (
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            axum::Json(serde_json::json!({
                "status": "unhealthy",
                "service": "worker",
                "error": e.to_string()
            })),
        ),
    }
}

/// Initialize split providers from the canonical registry in `split_provider::all_providers()`.
///
/// All provider registrations live in one place (`split_provider/mod.rs`), so
/// adding a new provider never requires touching the worker binary.
fn init_split_providers(
    clients: &ProviderClients,
) -> HashMap<SplitProviderType, Arc<dyn SplitProvider>> {
    all_providers(clients)
}

/// Startup recovery: find all RUNNING jobs and mark them as FAILED.
///
/// These jobs were mid-execution when the worker died. PENDING jobs are left as-is —
/// the poll loop will pick them up naturally.
fn startup_recovery(pool: &DbPool) {
    tracing::info!("Running startup recovery...");

    match BackgroundJobRepository::find_stale_jobs(pool) {
        Ok(stale_jobs) => {
            if stale_jobs.is_empty() {
                tracing::info!("No stale RUNNING jobs found");
                return;
            }

            tracing::warn!("Found {} stale RUNNING job(s)", stale_jobs.len());

            for job in stale_jobs {
                match BackgroundJobRepository::update_failed(
                    pool,
                    job.id,
                    "Interrupted by worker restart. Please retry.",
                ) {
                    Ok(_) => {
                        tracing::info!(
                            "Marked stale job {} ({:?}) as FAILED",
                            job.id,
                            job.job_type
                        );
                    }
                    Err(e) => {
                        tracing::error!("Failed to mark stale job {} as FAILED: {}", job.id, e);
                    }
                }
            }
        }
        Err(e) => {
            tracing::error!("Failed to query stale jobs: {}", e);
        }
    }
}

/// Run cleanup: delete terminal jobs (COMPLETED/FAILED) older than 1 year.
fn run_cleanup(pool: &DbPool) {
    let one_year_ago = Utc::now() - Duration::days(365);
    tracing::info!(
        "Running cleanup of terminal jobs older than {}...",
        one_year_ago.format("%Y-%m-%d")
    );

    match BackgroundJobRepository::cleanup_old_jobs(pool, one_year_ago) {
        Ok(count) => {
            if count > 0 {
                tracing::info!("Cleaned up {} old job(s)", count);
            } else {
                tracing::info!("No old jobs to clean up");
            }
        }
        Err(e) => {
            tracing::error!("Failed to clean up old jobs: {}", e);
        }
    }
}

/// Purge soft-deleted transactions that have exceeded the retention period.
///
/// Delegates to [`trash_purge_service::purge_expired_soft_deleted`] (#163): each
/// expired transaction (a transfer as a pair) first finishes any remote delete it
/// still owes and is KEPT in the trash while that fails, then is permanently deleted
/// in one DB transaction, the same way the user's permanent delete works.
async fn purge_soft_deleted_transactions(
    pool: &DbPool,
    sync_service: &SplitSyncService,
    retention_days: i64,
) -> usize {
    let cutoff = Utc::now() - Duration::days(retention_days);
    tracing::info!(
        "Purging soft-deleted transactions older than {} (retention: {} days)",
        cutoff.format("%Y-%m-%d %H:%M:%S UTC"),
        retention_days
    );

    match trash_purge_service::purge_expired_soft_deleted(pool, Some(sync_service), cutoff).await {
        Ok(outcome) => {
            tracing::info!(
                "Trash purge: {} purged, {} kept (remote delete still owed), {} failed",
                outcome.purged,
                outcome.kept_owed_remote_delete,
                outcome.failed
            );
            outcome.purged
        }
        Err(e) => {
            tracing::error!("Failed to query expired soft-deleted transactions: {}", e);
            0
        }
    }
}

/// Main poll loop: checks for PENDING jobs, dispatches them, and handles daily cleanup.
async fn run_poll_loop(
    pool: DbPool,
    split_providers: HashMap<SplitProviderType, Arc<dyn SplitProvider>>,
    investment_providers: HashMap<InvestmentProviderType, Arc<dyn InvestmentProvider>>,
    bank_providers: HashMap<BankProviderType, Arc<dyn BankProvider>>,
    sync_service: SplitSyncService,
    price_service: PriceService,
    zerodha: ZerodhaService,
    poll_interval_secs: u64,
) {
    let split_providers = Arc::new(split_providers);
    let investment_providers = Arc::new(investment_providers);
    let bank_providers = Arc::new(bank_providers);
    let running_types: Arc<RwLock<HashSet<JobType>>> = Arc::new(RwLock::new(HashSet::new()));
    let mut last_cleanup_date = Utc::now().date_naive();

    // Read soft-delete retention days from config (once at loop start)
    let retention_days = master_of_coin_backend::Config::from_env()
        .map(|c| c.soft_delete_retention_days)
        .unwrap_or(30);

    tracing::info!("✨ Worker poll loop started");

    loop {
        // Check for daily cleanup at 00:00 UTC
        let today = Utc::now().date_naive();
        if today != last_cleanup_date {
            tracing::info!("Date changed to {} — running daily cleanup", today);
            run_cleanup(&pool);
            purge_soft_deleted_transactions(&pool, &sync_service, retention_days).await;
            last_cleanup_date = today;
        }

        match price_service::queue_daily_refresh(&pool, Utc::now()).await {
            Ok(0) => {}
            Ok(count) => tracing::info!("Queued {} daily price refresh(es)", count),
            Err(e) => tracing::error!("Failed to queue the daily price refreshes: {}", e),
        }

        // Get currently running job types to exclude from polling
        let exclude_types: Vec<JobType> = {
            let running = running_types.read().await;
            running.iter().copied().collect()
        };

        // Poll for the next pending job (excluding types already running)
        match BackgroundJobRepository::find_next_pending(&pool, &exclude_types) {
            Ok(Some(job)) => {
                let job_id = job.id;
                let job_type = job.job_type;

                tracing::info!(
                    "Found pending job {} (type: {:?}, user: {})",
                    job_id,
                    job_type,
                    job.user_id
                );

                // Mark as RUNNING
                match BackgroundJobRepository::update_running(&pool, job_id) {
                    Ok(_) => {
                        tracing::info!("Job {} marked as RUNNING", job_id);
                    }
                    Err(e) => {
                        tracing::error!(
                            "Failed to mark job {} as RUNNING: {}. Skipping.",
                            job_id,
                            e
                        );
                        // Sleep briefly and retry on next iteration
                        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                        continue;
                    }
                }

                // Track this job type as running
                {
                    let mut running = running_types.write().await;
                    running.insert(job_type);
                }

                // Spawn the job execution in a separate task for concurrency
                let pool_clone = pool.clone();
                let split_providers_clone = Arc::clone(&split_providers);
                let investment_providers_clone = Arc::clone(&investment_providers);
                let bank_providers_clone = Arc::clone(&bank_providers);
                let sync_service_clone = sync_service.clone();
                let price_service_clone = price_service.clone();
                let zerodha_clone = zerodha.clone();
                let running_types_clone = Arc::clone(&running_types);

                tokio::spawn(async move {
                    execute_job(
                        &pool_clone,
                        &split_providers_clone,
                        &investment_providers_clone,
                        &bank_providers_clone,
                        &sync_service_clone,
                        &price_service_clone,
                        &zerodha_clone,
                        job_id,
                        job_type,
                        job.user_id,
                        job.input,
                    )
                    .await;

                    // Remove this job type from the running set
                    let mut running = running_types_clone.write().await;
                    running.remove(&job_type);
                });
            }
            Ok(None) => {
                // No pending jobs — sleep and try again
                tracing::debug!("No pending jobs found, sleeping...");
            }
            Err(e) => {
                tracing::error!("Error polling for pending jobs: {}", e);
            }
        }

        // Check and trigger due schedules (parallel with job execution)
        let pool_for_schedules = pool.clone();
        tokio::spawn(async move {
            check_and_trigger_schedules(&pool_for_schedules).await;
        });

        wait_for_next_poll(&pool, poll_interval_secs).await;
    }
}

/// Sleep for the poll interval, or until a bank import or a bulk sync is queued.
async fn wait_for_next_poll(pool: &DbPool, poll_interval_secs: u64) {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(poll_interval_secs);
    loop {
        let check = tokio::time::Instant::now() + std::time::Duration::from_secs(IMPORT_CHECK_SECS);
        if check >= deadline {
            tokio::time::sleep_until(deadline).await;
            return;
        }
        tokio::time::sleep_until(check).await;
        for job_type in [JobType::BankImport, JobType::BulkSync] {
            match BackgroundJobRepository::has_pending(pool, job_type) {
                Ok(true) => return,
                Ok(false) => {}
                Err(e) => tracing::error!("Error checking for queued {:?} jobs: {}", job_type, e),
            }
        }
    }
}

/// Check for due schedules and trigger them by creating background jobs.
///
/// For each active schedule whose `next_run_at <= NOW()`:
/// 1. Build the job input from the schedule's `job_type` and `parameters`
/// 2. Create a `NewBackgroundJob` with the schedule's `job_type` and `user_id`
/// 3. Compute the next `next_run_at` via `compute_next_run_after(cron_expr, now)`
/// 4. Call `ScheduleRepository::trigger_schedule()` (transactional: INSERT job + UPDATE schedule)
async fn check_and_trigger_schedules(pool: &DbPool) {
    let due_schedules = match ScheduleRepository::find_due_schedules(pool) {
        Ok(schedules) => schedules,
        Err(e) => {
            tracing::error!("Failed to query due schedules: {}", e);
            return;
        }
    };

    if due_schedules.is_empty() {
        tracing::debug!("No due schedules found");
        return;
    }

    tracing::info!("Found {} due schedule(s)", due_schedules.len());

    let now = Utc::now();

    for schedule in due_schedules {
        // Build the job (input from job_type and parameters) via the shared service
        let new_job = schedule_service::new_job_for(&schedule, now);

        // Compute next_run_at from the cron expression
        let next_run_at = match compute_next_run_after(&schedule.cron_expr, now) {
            Ok(next) => next,
            Err(e) => {
                tracing::error!(
                    "Failed to compute next_run_at for schedule {} (cron='{}'): {}",
                    schedule.id,
                    schedule.cron_expr,
                    e
                );
                continue;
            }
        };

        // Bank syncs whose connection needs the user (consent expired or
        // disconnected) are skipped, not queued: the bank would refuse again.
        match schedule_service::should_skip_run(pool, &schedule).await {
            Ok(true) => {
                match ScheduleRepository::skip_run(pool, schedule.id, next_run_at) {
                    Ok(_) => tracing::info!(
                        "Skipped schedule {} ({:?}): its bank connection needs reconnecting",
                        schedule.id,
                        schedule.job_type
                    ),
                    Err(e) => tracing::error!(
                        "Failed to skip schedule {} ({:?}): {}",
                        schedule.id,
                        schedule.job_type,
                        e
                    ),
                }
                continue;
            }
            Ok(false) => {}
            Err(e) => {
                tracing::error!(
                    "Failed to check schedule {} before triggering: {}",
                    schedule.id,
                    e
                );
                continue;
            }
        }

        // Trigger the schedule (transactional: INSERT job + UPDATE schedule)
        match ScheduleRepository::trigger_schedule(pool, schedule.id, new_job, next_run_at) {
            Ok(_job) => {
                tracing::info!(
                    "Triggered schedule {} ({:?}) for user {}",
                    schedule.id,
                    schedule.job_type,
                    schedule.user_id
                );
            }
            Err(e) => {
                tracing::error!(
                    "Failed to trigger schedule {} ({:?}): {}",
                    schedule.id,
                    schedule.job_type,
                    e
                );
            }
        }
    }
}

/// Execute a single job by dispatching to the appropriate service based on job_type.
async fn execute_job(
    pool: &DbPool,
    split_providers: &HashMap<SplitProviderType, Arc<dyn SplitProvider>>,
    investment_providers: &HashMap<InvestmentProviderType, Arc<dyn InvestmentProvider>>,
    bank_providers: &HashMap<BankProviderType, Arc<dyn BankProvider>>,
    sync_service: &SplitSyncService,
    price_service: &PriceService,
    zerodha: &ZerodhaService,
    job_id: uuid::Uuid,
    job_type: JobType,
    user_id: uuid::Uuid,
    input: Option<serde_json::Value>,
) {
    tracing::info!("Executing job {} (type: {:?})", job_id, job_type);

    let result = match job_type {
        JobType::DriftDetection => {
            execute_drift_detection(pool, split_providers, user_id, input).await
        }
        JobType::BulkSync => execute_bulk_sync_job(sync_service, pool, user_id, input).await,
        JobType::PortfolioSync => {
            execute_portfolio_sync_job(pool, investment_providers, zerodha, user_id, input).await
        }
        JobType::BankSync => execute_bank_sync_job(pool, &bank_providers, user_id, input).await,
        JobType::BankImport => {
            bank_import_service::run_job(pool, Some(sync_service), job_id, user_id, input).await
        }
        JobType::PriceRefresh => execute_price_refresh_job(price_service, user_id).await,
    };

    match result {
        Ok(result_json) => {
            match BackgroundJobRepository::update_completed(pool, job_id, result_json) {
                Ok(_) => {
                    tracing::info!("Job {} completed successfully", job_id);
                }
                Err(e) => {
                    tracing::error!(
                        "Job {} succeeded but failed to update status: {}",
                        job_id,
                        e
                    );
                }
            }
        }
        Err(error_msg) => match BackgroundJobRepository::update_failed(pool, job_id, &error_msg) {
            Ok(_) => {
                tracing::warn!("Job {} failed: {}", job_id, error_msg);
            }
            Err(e) => {
                tracing::error!(
                    "Job {} failed ({}) and failed to update status: {}",
                    job_id,
                    error_msg,
                    e
                );
            }
        },
    }
}

/// Execute a drift detection job.
///
/// Parses the input as `DriftDetectionRequest`, calls `detect_drift()`,
/// and returns the serialized `DriftReport` or an error message.
async fn execute_drift_detection(
    pool: &DbPool,
    providers: &HashMap<SplitProviderType, Arc<dyn SplitProvider>>,
    user_id: uuid::Uuid,
    input: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    // Parse input
    let input_json = input.ok_or_else(|| "Missing input for drift detection job".to_string())?;

    let request: DriftDetectionRequest = serde_json::from_value(input_json)
        .map_err(|e| format!("Failed to parse drift detection input: {}", e))?;

    tracing::info!(
        "Running drift detection for user {} from {} to {}",
        user_id,
        request.start_date,
        request.end_date
    );

    // Call the drift detection service
    let report = drift_detection_service::detect_drift(
        pool,
        providers,
        user_id,
        request.start_date,
        request.end_date,
    )
    .await
    .map_err(|e| format!("Drift detection failed: {}", e))?;

    // Serialize the report to JSON
    let result_json = serde_json::to_value(&report)
        .map_err(|e| format!("Failed to serialize drift report: {}", e))?;

    Ok(result_json)
}

/// Execute a bulk sync job.
///
/// Parses the input as `BulkSyncRequest`, calls `execute_bulk_sync()`,
/// and returns the serialized `BulkSyncReport`. Unlike drift detection which
/// can fail (returns `ApiResult`), `execute_bulk_sync` always returns a
/// `BulkSyncReport` — individual item failures are captured in the report.
async fn execute_bulk_sync_job(
    sync_service: &SplitSyncService,
    pool: &DbPool,
    user_id: uuid::Uuid,
    input: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    // Parse input
    let input_json = input.ok_or_else(|| "Missing input for bulk sync job".to_string())?;

    let request: BulkSyncRequest = serde_json::from_value(input_json)
        .map_err(|e| format!("Failed to parse bulk sync input: {}", e))?;

    tracing::info!(
        "Running bulk sync for user {} with {} item(s)",
        user_id,
        request.items.len()
    );

    // A job started from the web app sends only what the user confirmed (#114).
    let guarded = request.confirmed_writes.map(|tokens| {
        let confirmed = ConfirmedWrites::new(tokens);
        sync_service
            .with_wrapped_providers(|provider| GuardedProvider::wrap(provider, confirmed.clone()))
    });
    let sync_service = guarded.as_ref().unwrap_or(sync_service);

    // Call the bulk sync service — always returns a report (never errors)
    let report = bulk_sync_service::run_bulk_sync(
        sync_service,
        pool,
        user_id,
        request.items,
        request.keep_mismatches,
    )
    .await;

    tracing::info!(
        "Bulk sync completed: {} succeeded, {} failed out of {} total",
        report.summary.succeeded,
        report.summary.failed,
        report.summary.total
    );

    // Serialize the report to JSON
    serde_json::to_value(&report)
        .map_err(|e| format!("Failed to serialize bulk sync report: {}", e))
}

/// Execute a portfolio sync job.
///
/// Calls `portfolio_sync_service::execute_portfolio_sync()` which fetches
/// current stock values from brokerage APIs and creates adjustment transactions
/// to reconcile account balances.
async fn execute_portfolio_sync_job(
    pool: &DbPool,
    investment_providers: &HashMap<InvestmentProviderType, Arc<dyn InvestmentProvider>>,
    zerodha: &ZerodhaService,
    user_id: uuid::Uuid,
    input: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    tracing::info!("Running portfolio sync for user {}", user_id);

    portfolio_sync_service::execute_portfolio_sync(
        pool,
        investment_providers,
        zerodha,
        user_id,
        input,
    )
    .await
}

/// Execute a price refresh job: fetch the closing prices of everything the user holds.
/// A symbol that fails is listed in the report and keeps its last price.
async fn execute_price_refresh_job(
    price_service: &PriceService,
    user_id: uuid::Uuid,
) -> Result<serde_json::Value, String> {
    let report = price_service
        .refresh(user_id, None)
        .await
        .map_err(|e| format!("Price refresh failed: {}", e))?;
    serde_json::to_value(&report)
        .map_err(|e| format!("Failed to serialize price refresh report: {}", e))
}

/// Execute a bank sync job.
///
/// Parses the input to extract `bank_provider_id` and optional date range,
/// calls `bank_sync_service::sync_bank_transactions()`, and returns the
/// serialized `BankSyncReport` or an error message.
async fn execute_bank_sync_job(
    pool: &DbPool,
    bank_providers: &HashMap<BankProviderType, Arc<dyn BankProvider>>,
    user_id: uuid::Uuid,
    input: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    let input_json = input.ok_or_else(|| "Missing input for bank sync job".to_string())?;

    let bank_provider_id_str = input_json
        .get("bank_provider_id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "Missing bank_provider_id in input".to_string())?;

    let bank_provider_id = uuid::Uuid::parse_str(bank_provider_id_str)
        .map_err(|e| format!("Invalid bank_provider_id: {}", e))?;

    let from_date = input_json
        .get("from_date")
        .and_then(|v| v.as_str())
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc));

    let to_date = input_json
        .get("to_date")
        .and_then(|v| v.as_str())
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc));

    tracing::info!(
        "Running bank sync for user {} provider {} (from: {:?}, to: {:?})",
        user_id,
        bank_provider_id,
        from_date,
        to_date
    );

    let report = bank_sync_service::sync_bank_transactions(
        pool,
        bank_providers,
        user_id,
        bank_provider_id,
        from_date,
        to_date,
    )
    .await
    .map_err(|e| bank_sync_service::job_error_message(&e))?;

    serde_json::to_value(&report)
        .map_err(|e| format!("Failed to serialize bank sync report: {}", e))
}
