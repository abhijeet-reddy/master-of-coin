//! Running a request without effect, and describing what it would have written elsewhere.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use bigdecimal::BigDecimal;
use chrono::DateTime;
use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::r2d2::{ConnectionManager, CustomizeConnection, Pool};
use r2d2::HandleEvent;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use uuid::Uuid;

use super::recorder::{Before, GroupMove, RecordedWrite, RecordingProvider, WriteLog};
use super::{
    ChangedField, ExternalWrite, ExternalWriteMode, FieldChange, PersonEffect, UNPREVIEWED,
    WriteAction, provider_name,
};
use crate::errors::{ApiError, ApiResult};
use crate::models::SplitProvider as SplitProviderModel;
use crate::models::background_job::BackgroundJob;
use crate::models::bank_import::{BankImportInput, BankImportRow};
use crate::models::bulk_sync::BulkSyncRequest;
use crate::schema::{
    accounts, background_jobs, bank_providers, people, person_split_configs, split_providers,
    split_sync_records, transaction_splits, transactions,
};
use crate::services::split_provider::{ExternalExpenseDetail, expense_url};
use crate::services::split_sync_service::SplitSyncService;
use crate::services::{bank_import_service, bulk_sync_service};
use crate::types::{JobType, SplitProviderType};
use crate::{AppState, DbPool};

/// Each rehearsal opens its own database connection.
const MAX_REHEARSALS: usize = 4;
static REHEARSALS: LazyLock<Arc<Semaphore>> =
    LazyLock::new(|| Arc::new(Semaphore::new(MAX_REHEARSALS)));

/// Time a bulk sync, or the splits of an import, may take to rehearse. The items left over
/// are listed as a number.
const BULK_SYNC_BUDGET: Duration = Duration::from_secs(20);

/// Everything runs on ONE connection, so a function that asks the pool for a second one
/// while holding the first would wait for itself. It fails after this time instead, and
/// the rehearsal says that it could not see everything.
const SECOND_CONNECTION_TIMEOUT: Duration = Duration::from_secs(5);

/// Opens the transaction that is never committed.
#[derive(Debug)]
struct NeverCommit;

impl CustomizeConnection<PgConnection, diesel::r2d2::Error> for NeverCommit {
    fn on_acquire(&self, conn: &mut PgConnection) -> Result<(), diesel::r2d2::Error> {
        conn.begin_test_transaction()
            .map_err(diesel::r2d2::Error::QueryError)?;
        // The rows it locks stay locked while providers are read, and so might rows it
        // waits for.
        conn.batch_execute("SET LOCAL lock_timeout = '5s'")
            .map_err(diesel::r2d2::Error::QueryError)
    }
}

#[derive(Debug, Clone, Default)]
struct Timeouts(Arc<AtomicBool>);

impl HandleEvent for Timeouts {
    fn handle_timeout(&self, _event: r2d2::event::TimeoutEvent) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// A request being run without effect.
pub struct Rehearsal {
    state: AppState,
    log: Arc<WriteLog>,
    timeouts: Timeouts,
    /// The database as everyone else sees it.
    committed: DbPool,
    _permit: OwnedSemaphorePermit,
}

/// What a rehearsal found.
pub struct Findings {
    pub writes: Vec<ExternalWrite>,
    /// Lets the confirmed request send exactly these writes, and the ones that need no
    /// question because the request states them as the user's choice.
    pub tokens: Vec<String>,
}

impl Rehearsal {
    pub async fn start(state: &AppState) -> ApiResult<Self> {
        let permit = REHEARSALS
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| ApiError::Internal)?;
        let timeouts = Timeouts::default();
        let handler = Box::new(timeouts.clone());
        let url = state.config.database.url.clone();
        let pool: DbPool = tokio::task::spawn_blocking(move || {
            Pool::builder()
                .max_size(1)
                // The check is a query, which fails after an error inside the transaction.
                // The pool would then swap in a new connection and lose what was written.
                .test_on_check_out(false)
                .connection_timeout(SECOND_CONNECTION_TIMEOUT)
                .connection_customizer(Box::new(NeverCommit))
                .event_handler(handler)
                .build(ConnectionManager::<PgConnection>::new(url))
        })
        .await
        .map_err(|_| ApiError::Internal)?
        .map_err(|e| {
            tracing::error!("Could not open a connection for a rehearsal: {}", e);
            ApiError::Internal
        })?;

        let log = Arc::new(WriteLog::default());
        let split_sync = state.split_sync.as_ref().map(|service| {
            service.for_rehearsal(pool.clone(), log.clone(), |provider| {
                RecordingProvider::wrap(provider, log.clone())
            })
        });
        Ok(Self {
            committed: state.db.clone(),
            state: AppState {
                db: pool,
                split_sync,
                external_writes: ExternalWriteMode::Rehearsal(log.clone()),
                ..state.clone()
            },
            log,
            timeouts,
            _permit: permit,
        })
    }

    /// The state to run the request with.
    pub fn state(&self) -> AppState {
        self.state.clone()
    }

    /// Follow the jobs the request queued, describe every recorded write, and roll back.
    /// `succeeded` is whether the request itself did.
    pub async fn finish(self, user_id: Uuid, succeeded: bool) -> ApiResult<Findings> {
        let mut extra = Vec::new();
        // A query that failed outside a nested transaction makes every later one fail too,
        // where the real run would have gone on. So nothing after it was rehearsed.
        let usable = self.connection()?.batch_execute("SELECT 1").is_ok();
        if usable && succeeded {
            self.follow_jobs(user_id, &mut extra).await?;
        }
        if self.timeouts.0.load(Ordering::SeqCst) || (succeeded && !usable) {
            tracing::error!(
                "Incomplete rehearsal for user {}: connection timeout {}, transaction usable {}",
                user_id,
                self.timeouts.0.load(Ordering::SeqCst),
                usable
            );
            extra.push(unpreviewed(
                "Something here could not be previewed".to_string(),
                "This may also change expenses on your split providers.",
            ));
        }

        let recorded = self.log.writes();
        // As it is now, and as the request leaves it. An expense the request adds is only in
        // the second, and one whose transaction it deletes for good only in the first.
        let mut now = Context::default();
        let mut then = Context::default();
        if !recorded.is_empty() {
            let mut conn = self.committed.get().map_err(|_| ApiError::Internal)?;
            now = Context::load(&mut conn, user_id, &recorded)?;
            if usable {
                then = Context::load(&mut *self.connection()?, user_id, &recorded)?;
            }
        }

        let mut tokens: Vec<String> = recorded.iter().map(|w| w.token.clone()).collect();
        tokens.extend(self.log.group_tokens());
        if extra.iter().any(|w| w.action == WriteAction::Unknown) {
            tokens.push(UNPREVIEWED.to_string());
        }
        let public_url = self.state.config.splitpro_public_url.as_deref();
        let writes = recorded
            .iter()
            .filter(|write| !self.log.is_chosen(write))
            .map(|write| self.describe(write, &now, &then, public_url))
            .chain(self.log.other_writes())
            .chain(extra)
            .collect();

        // Closing the connection would do it too, but only after the locks are missed.
        if let Ok(mut conn) = self.connection() {
            let _ = conn.batch_execute("ROLLBACK");
        }
        Ok(Findings { writes, tokens })
    }

    fn connection(&self) -> ApiResult<crate::db::DbConnection> {
        crate::db::get_connection(&self.state.db).map_err(|e| {
            tracing::error!("Rehearsal connection: {}", e);
            ApiError::Internal
        })
    }

    /// A job runs later, in the worker, so what it writes is not in the log yet.
    async fn follow_jobs(&self, user_id: Uuid, extra: &mut Vec<ExternalWrite>) -> ApiResult<()> {
        // `now()` stays the same for a whole transaction, and `created_at` defaults to it.
        let jobs = background_jobs::table
            .filter(background_jobs::user_id.eq(user_id))
            .filter(background_jobs::created_at.eq(diesel::dsl::now))
            .load::<BackgroundJob>(&mut self.connection()?)?;
        for job in jobs {
            match job.job_type {
                // Only reads.
                JobType::DriftDetection | JobType::PriceRefresh => {}
                // Writes nothing at the bank, but its splits go to their providers.
                JobType::BankImport => {
                    if let Some(service) = self.state.split_sync.as_ref() {
                        self.rehearse_bank_import(service, user_id, job.input, extra)
                            .await;
                    }
                }
                JobType::BulkSync => {
                    if let Some(service) = self.state.split_sync.as_ref() {
                        self.rehearse_bulk_sync(service, user_id, job.input, extra)
                            .await;
                    }
                }
                JobType::BankSync => {
                    let write = self.describe_bank_sync(job.input.unwrap_or_default())?;
                    extra.push(write);
                }
                JobType::PortfolioSync => {
                    let write = self.describe_portfolio_sync(job.input.unwrap_or_default())?;
                    extra.push(write);
                }
            }
        }
        Ok(())
    }

    async fn rehearse_bulk_sync(
        &self,
        service: &SplitSyncService,
        user_id: Uuid,
        input: Option<serde_json::Value>,
        extra: &mut Vec<ExternalWrite>,
    ) {
        // Input the worker cannot read either: the job fails and writes nothing.
        let Some(Ok(request)) = input.map(serde_json::from_value::<BulkSyncRequest>) else {
            return;
        };
        let started = Instant::now();
        let mut items = request.items.into_iter();
        for item in items.by_ref() {
            bulk_sync_service::run_bulk_sync(
                service,
                &self.state.db,
                user_id,
                vec![item],
                request.keep_mismatches,
            )
            .await;
            if started.elapsed() > BULK_SYNC_BUDGET {
                break;
            }
        }
        extra.extend(too_many(items.len()));
    }

    /// Import the rows that have splits, which sends those splits.
    async fn rehearse_bank_import(
        &self,
        service: &SplitSyncService,
        user_id: Uuid,
        input: Option<serde_json::Value>,
        extra: &mut Vec<ExternalWrite>,
    ) {
        // Input the worker cannot read either: the job fails and writes nothing.
        let Some(Ok(mut input)) = input.map(serde_json::from_value::<BankImportInput>) else {
            return;
        };
        let rows = std::mem::take(&mut input.transactions);
        input.links.clear();
        let started = Instant::now();
        let mut rows = rows.into_iter().filter(BankImportRow::is_split);
        let mut stopped = 0;
        for row in rows.by_ref() {
            let one = BankImportInput {
                transactions: vec![row],
                ..input.clone()
            };
            let imported =
                bank_import_service::import(&self.state.db, Some(service), user_id, one, |_| {})
                    .await;
            if let Err(e) = imported {
                // The rows left are listed as a number.
                tracing::warn!("Rehearsal of a bank import stopped: {}", e);
                stopped = 1;
                break;
            }
            if started.elapsed() > BULK_SYNC_BUDGET {
                break;
            }
        }
        extra.extend(too_many(rows.count() + stopped));
    }

    fn describe_bank_sync(&self, input: serde_json::Value) -> ApiResult<ExternalWrite> {
        let provider_id = input["bank_provider_id"]
            .as_str()
            .and_then(|id| Uuid::parse_str(id).ok());
        let account = match provider_id {
            Some(id) => bank_providers::table
                .inner_join(accounts::table)
                .filter(bank_providers::id.eq(id))
                .select(accounts::name)
                .first::<String>(&mut self.connection()?)
                .optional()?,
            None => None,
        };
        Ok(fetch(
            match account {
                Some(name) => format!("Fetch transactions from your bank for “{}”", name),
                None => "Fetch transactions from your bank".to_string(),
            },
            "They wait for your review before any is added.",
        ))
    }

    fn describe_portfolio_sync(&self, input: serde_json::Value) -> ApiResult<ExternalWrite> {
        let account_id = input["account_id"]
            .as_str()
            .and_then(|id| Uuid::parse_str(id).ok());
        let account = match account_id {
            Some(id) => accounts::table
                .find(id)
                .select(accounts::name)
                .first::<String>(&mut self.connection()?)
                .optional()?,
            None => None,
        };
        Ok(fetch(
            match account {
                Some(name) => format!("Fetch the value of “{}” from its broker", name),
                None => "Fetch the value of every connected investment account".to_string(),
            },
            "The balance here is adjusted to match. Nothing is bought or sold.",
        ))
    }

    fn describe(
        &self,
        write: &RecordedWrite,
        now: &Context,
        then: &Context,
        splitpro_public_url: Option<&str>,
    ) -> ExternalWrite {
        let key = (write.provider, write.expense_id.clone());
        let current = now.owners.get(&key);
        let owner = then.owners.get(&key).or(current);
        let before = match &write.before {
            Before::Expense(expense) => Some(expense),
            _ => None,
        };
        let after = write.after.as_ref();
        let shown = after.or(before);

        let title = shown
            .map(|e| e.description.trim().to_string())
            .filter(|t| !t.is_empty())
            .or_else(|| owner.map(|o| o.title.clone()))
            .map_or_else(
                || format!("expense {}", write.expense_id),
                |t| format!("“{}”", t),
            );
        let service = provider_name(write.provider);
        let summary = match write.action {
            WriteAction::Create => format!("Add {} to {}", title, service),
            WriteAction::Delete => format!("Delete {} from {}", title, service),
            WriteAction::Restore => format!("Bring back {} on {}", title, service),
            _ => format!("Update {} on {}", title, service),
        };

        let currency_of = |e: &ExternalExpenseDetail| {
            Some(e.currency_code.clone()).filter(|code| !code.is_empty())
        };
        let old_currency = before.and_then(currency_of);
        let currency = after
            .and_then(currency_of)
            .or_else(|| old_currency.clone())
            .or_else(|| owner.map(|o| o.currency.clone()));
        let currency_before = old_currency.filter(|old| Some(old) != currency.as_ref());

        let mut changes = Vec::new();
        let known = !matches!(write.before, Before::Unknown);
        if let (Some(old), Some(new)) = (before, after) {
            changes.extend(changed(
                ChangedField::Title,
                Some(old.description.trim()),
                Some(new.description.trim()),
            ));
        }
        let total = |e: &ExternalExpenseDetail| e.cost.parse::<BigDecimal>().ok();
        let (old_total, new_total) = (before.and_then(total), after.and_then(total));
        // 100 USD and 100 EUR are not the same total.
        if known && (old_total != new_total || currency_before.is_some()) {
            let text = |t: Option<BigDecimal>| t.map(|t| t.with_scale(2).to_string());
            changes.push(FieldChange {
                field: ChangedField::Total,
                before: text(old_total),
                after: text(new_total),
            });
        }
        if let (Some(old), Some(new)) = (before, after) {
            let day = |e: &ExternalExpenseDetail| {
                DateTime::parse_from_rfc3339(&e.date)
                    .ok()
                    .map(|d| d.to_utc().date_naive().to_string())
            };
            if let (Some(old), Some(new)) = (day(old), day(new)) {
                changes.extend(changed(ChangedField::Date, Some(&old), Some(&new)));
            }
        }
        let group_name = |id: &str| {
            self.log
                .group_name(write.provider, id)
                .unwrap_or_else(|| format!("group {}", id))
        };
        let old_group = current.and_then(|o| o.group.as_deref()).map(group_name);
        let new_group = match write.group {
            GroupMove::Into(id) => Some(group_name(&id.to_string())),
            GroupMove::Out => None,
            GroupMove::None => old_group.clone(),
        };
        if write.action != WriteAction::Delete {
            changes.extend(changed(
                ChangedField::Group,
                old_group.as_deref(),
                new_group.as_deref(),
            ));
        }

        let note = match (&write.before, write.action, after) {
            (Before::Unknown, _, _) => {
                Some("It could not be read just now, so what it looks like today is not shown.")
            }
            (Before::Absent, WriteAction::Delete, _) => {
                Some("It is no longer there, so nothing changes for anyone.")
            }
            (Before::Absent, WriteAction::Update, _) => {
                Some("It is no longer there, so this may fail.")
            }
            (_, WriteAction::Restore, None) => {
                Some("Everyone owes what they did before it was deleted.")
            }
            _ => None,
        };

        ExternalWrite {
            action: write.action,
            summary,
            transaction_id: owner.map(|o| o.transaction_id).filter(|_| !write.is_new()),
            expense_url: now
                .providers
                .get(&write.provider)
                .filter(|_| !write.is_new())
                .and_then(|p| expense_url(p, &write.expense_id, splitpro_public_url)),
            people: people_effects(write, now, currency_before.is_none()),
            currency,
            currency_before,
            changes,
            note: note.map(str::to_string),
        }
    }
}

/// Stands for the transactions a rehearsal had no time for.
fn too_many(left: usize) -> Option<ExternalWrite> {
    (left > 0).then(|| {
        unpreviewed(
            format!(
                "Sync {} more transaction{}",
                left,
                if left == 1 { "" } else { "s" }
            ),
            "There were too many to preview, so what these change is not listed.",
        )
    })
}

fn unpreviewed(summary: String, note: &str) -> ExternalWrite {
    ExternalWrite {
        action: WriteAction::Unknown,
        ..plain(summary, note)
    }
}

fn fetch(summary: String, note: &str) -> ExternalWrite {
    plain(summary, note)
}

fn plain(summary: String, note: &str) -> ExternalWrite {
    ExternalWrite {
        action: WriteAction::Fetch,
        summary,
        transaction_id: None,
        expense_url: None,
        currency: None,
        currency_before: None,
        changes: Vec::new(),
        people: Vec::new(),
        note: Some(note.to_string()),
    }
}

fn changed(field: ChangedField, before: Option<&str>, after: Option<&str>) -> Option<FieldChange> {
    (before != after).then(|| FieldChange {
        field,
        before: before.map(str::to_string),
        after: after.map(str::to_string),
    })
}

/// What everyone else on the expense owes before and after, in the expense's order. The
/// two are only subtracted when they are in the `same_currency`.
fn people_effects(
    write: &RecordedWrite,
    context: &Context,
    same_currency: bool,
) -> Vec<PersonEffect> {
    let owes = |expense: Option<&ExternalExpenseDetail>, id: &str| -> BigDecimal {
        expense
            .and_then(|e| e.users.iter().find(|u| u.external_user_id == id))
            .map(|u| {
                let amount = |s: &str| s.trim().parse::<BigDecimal>().unwrap_or_default();
                amount(&u.owed_share) - amount(&u.paid_share)
            })
            .unwrap_or_default()
            .with_scale(2)
    };
    let before = match &write.before {
        Before::Expense(expense) => Some(expense),
        _ => None,
    };
    let after = write.after.as_ref();

    let mut people: Vec<(String, String)> = Vec::new();
    for user in [after, before].into_iter().flatten().flat_map(|e| &e.users) {
        let id = &user.external_user_id;
        // The user takes part without an id in expense details typed in by hand.
        if id.is_empty() || Some(id) == write.own_id.as_ref() {
            continue;
        }
        let name = context
            .names
            .get(&(write.provider, id.clone()))
            .cloned()
            .unwrap_or_else(|| {
                format!("{} {}", user.first_name, user.last_name)
                    .trim()
                    .to_string()
            });
        match people.iter_mut().find(|(known, _)| known == id) {
            Some((_, known_name)) if known_name.is_empty() => *known_name = name,
            Some(_) => {}
            None => people.push((id.clone(), name)),
        }
    }

    people
        .into_iter()
        .map(|(id, name)| {
            let owes_after = owes(after, &id);
            let owes_before = (!matches!(write.before, Before::Unknown)).then(|| owes(before, &id));
            PersonEffect {
                name: if name.is_empty() {
                    format!("User {}", id)
                } else {
                    name
                },
                change: owes_before
                    .as_ref()
                    .filter(|_| same_currency)
                    .map(|before| &owes_after - before),
                owes_before,
                owes_after,
            }
        })
        .collect()
}

struct Owner {
    transaction_id: Uuid,
    title: String,
    currency: String,
    /// The provider group Master of Coin last put it in.
    group: Option<String>,
}

/// What Master of Coin knows about the recorded expenses.
#[derive(Default)]
struct Context {
    providers: HashMap<SplitProviderType, SplitProviderModel>,
    /// People's names by their id on the provider.
    names: HashMap<(SplitProviderType, String), String>,
    owners: HashMap<(SplitProviderType, String), Owner>,
}

impl Context {
    fn load(conn: &mut PgConnection, user_id: Uuid, writes: &[RecordedWrite]) -> ApiResult<Self> {
        let models = split_providers::table
            .filter(split_providers::user_id.eq(user_id))
            .load::<SplitProviderModel>(conn)?;
        let types: HashMap<Uuid, SplitProviderType> =
            models.iter().map(|p| (p.id, p.provider_type)).collect();

        let names = person_split_configs::table
            .inner_join(people::table)
            .filter(people::user_id.eq(user_id))
            .select((
                person_split_configs::split_provider_id,
                person_split_configs::external_user_id,
                people::name,
            ))
            .load::<(Uuid, String, String)>(conn)?
            .into_iter()
            .filter_map(|(provider, id, name)| Some(((*types.get(&provider)?, id), name)))
            .collect();

        let ids: Vec<&str> = writes.iter().map(|w| w.expense_id.as_str()).collect();
        let provider_ids: Vec<Uuid> = types.keys().copied().collect();
        let records = split_sync_records::table
            .left_join(
                transaction_splits::table.on(transaction_splits::id
                    .nullable()
                    .eq(split_sync_records::transaction_split_id)),
            )
            .filter(split_sync_records::split_provider_id.eq_any(&provider_ids))
            .filter(split_sync_records::external_expense_id.eq_any(&ids))
            .select((
                split_sync_records::split_provider_id,
                split_sync_records::external_expense_id,
                split_sync_records::released_transaction_id,
                transaction_splits::transaction_id.nullable(),
                split_sync_records::external_group_id,
            ))
            .load::<(
                Uuid,
                Option<String>,
                Option<Uuid>,
                Option<Uuid>,
                Option<String>,
            )>(conn)?;
        let transaction_ids: Vec<Uuid> = records.iter().filter_map(|r| r.3.or(r.2)).collect();
        let transactions: HashMap<Uuid, (String, crate::types::CurrencyCode)> = transactions::table
            .inner_join(accounts::table)
            .filter(transactions::id.eq_any(&transaction_ids))
            .select((transactions::id, transactions::title, accounts::currency))
            .load::<(Uuid, String, crate::types::CurrencyCode)>(conn)?
            .into_iter()
            .map(|(id, title, currency)| (id, (title, currency)))
            .collect();
        let owners = records
            .into_iter()
            .filter_map(|(provider, expense, released, split_of, group)| {
                let transaction_id = split_of.or(released)?;
                let (title, currency) = transactions.get(&transaction_id)?;
                Some((
                    (*types.get(&provider)?, expense?),
                    Owner {
                        transaction_id,
                        title: title.clone(),
                        currency: currency.as_str().to_string(),
                        group,
                    },
                ))
            })
            .collect();

        Ok(Self {
            providers: models.into_iter().map(|p| (p.provider_type, p)).collect(),
            names,
            owners,
        })
    }
}
