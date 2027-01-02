//! Import API handlers
//!
//! - Parse a CSV file into rows to review
//! - Read a PDF statement, and check its rows against the account
//! - Bulk create transactions from the reviewed rows

use axum::{
    Extension, Json,
    extract::{Multipart, State, multipart::MultipartError},
    http::StatusCode,
};
use std::path::Path;
use uuid::Uuid;

use crate::{
    AppState,
    auth::context::AuthContext,
    errors::ApiError,
    models::{
        BulkCreateData, BulkCreateRequest, BulkCreateResponse, CheckRowsRequest, ParseData,
        ParseResponse, ParsedTransaction, StatementAnswer, parser_error::ParserError,
    },
    services::{
        account_service, csv_parser_service::*, import_service, statement, transaction_service,
    },
};

/// Parse CSV file and return transactions for preview
///
/// POST /api/v1/transactions/import/parse
///
/// # Request
///
/// Multipart form data with:
/// - `file`: CSV file
/// - `account_id`: UUID of target account
///
/// # Response
///
/// Returns parsed transactions with duplicate detection and validation
pub async fn parse_csv(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    mut multipart: Multipart,
) -> Result<Json<ParseResponse>, ApiError> {
    let user_id = auth_context.user_id();

    let mut file_data: Option<Vec<u8>> = None;
    let mut account_id: Option<Uuid> = None;
    let mut filename: Option<String> = None;

    // Extract multipart fields
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|_| ApiError::Validation("Invalid multipart data".to_string()))?
    {
        let name = field.name().unwrap_or("").to_string();

        match name.as_str() {
            "file" => {
                filename = field.file_name().map(|s| s.to_string());
                let data = field
                    .bytes()
                    .await
                    .map_err(|_| ApiError::Validation("Failed to read file data".to_string()))?;

                // Validate file size
                if data.len() > state.config.import.max_file_size {
                    return Err(ApiError::Validation(format!(
                        "File size exceeds maximum of {} bytes",
                        state.config.import.max_file_size
                    )));
                }

                file_data = Some(data.to_vec());
            }
            "account_id" => {
                let text = field
                    .text()
                    .await
                    .map_err(|_| ApiError::Validation("Invalid account_id".to_string()))?;
                account_id =
                    Some(Uuid::parse_str(&text).map_err(|_| {
                        ApiError::Validation("Invalid account_id format".to_string())
                    })?);
            }
            _ => {}
        }
    }

    let file_data = file_data.ok_or_else(|| ApiError::Validation("Missing file".to_string()))?;
    let account_id =
        account_id.ok_or_else(|| ApiError::Validation("Missing account_id".to_string()))?;
    let filename = filename.ok_or_else(|| ApiError::Validation("Missing filename".to_string()))?;

    // Verify account belongs to user
    account_service::get_account(&state.db, account_id, user_id).await?;

    // Get file extension
    let extension = Path::new(&filename)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{}", e))
        .ok_or_else(|| ApiError::Validation("Invalid file type".to_string()))?;

    // Get appropriate parser
    let parser =
        ParserFactory::get_parser(&extension).map_err(|e| ApiError::Validation(e.to_string()))?;

    // Parse file
    let transactions = parser
        .parse(&file_data, &state.config.import)
        .map_err(|e| ApiError::Validation(e.to_string()))?;

    to_review(&state, user_id, account_id, transactions).await
}

/// Read a PDF statement. Nothing is saved, and neither the file nor the password is kept.
///
/// POST /api/v1/transactions/import/statement
///
/// Multipart form data with:
/// - `file`: the PDF
/// - `password`: for a locked file
/// - `bank`: read it as this bank's statement, instead of recognising it
pub async fn read_statement(
    State(state): State<AppState>,
    mut form: Multipart,
) -> Result<Json<StatementAnswer>, ApiError> {
    let max = state.config.import.max_file_size;
    let too_large = || {
        let megabytes = max / (1024 * 1024);
        ApiError::Validation(format!("The file is larger than {megabytes} MB"))
    };
    let unreadable = |e: MultipartError| match e.status() {
        StatusCode::PAYLOAD_TOO_LARGE => too_large(),
        _ => ApiError::Validation("The upload could not be read".to_string()),
    };
    let mut file = None;
    let mut password = None;
    let mut bank = None;
    while let Some(field) = form.next_field().await.map_err(unreadable)? {
        match field.name() {
            Some("file") => file = Some(field.bytes().await.map_err(unreadable)?),
            Some("password") => password = Some(field.text().await.map_err(unreadable)?),
            Some("bank") => {
                let name = field.text().await.map_err(unreadable)?;
                let known = serde_json::from_value(name.into());
                bank = Some(known.map_err(|_| ApiError::Validation("Unknown bank".to_string()))?);
            }
            _ => {}
        }
    }
    let file = file.ok_or_else(|| ApiError::Validation("Missing file".to_string()))?;
    if file.len() > max {
        return Err(too_large());
    }
    let password = password.filter(|p| !p.is_empty());
    let read = statement::isolated::read(&state.statement_reader, &file, password, bank)
        .await
        .map_err(|e| {
            tracing::error!("The PDF reader failed: {e}");
            ApiError::Internal
        })?;
    Ok(Json(read.into()))
}

/// Check the rows of a statement against the account they are for.
///
/// POST /api/v1/transactions/import/check
pub async fn check_rows(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Json(request): Json<CheckRowsRequest>,
) -> Result<Json<ParseResponse>, ApiError> {
    let user_id = auth_context.user_id();
    let account = account_service::get_account(&state.db, request.account_id, user_id).await?;
    if account.currency != request.currency {
        return Err(ApiError::Validation(format!(
            "This statement is in {}, but {} is a {} account",
            request.currency.as_str(),
            account.name,
            account.currency.as_str()
        )));
    }
    let max = state.config.import.max_transactions;
    let found = request.rows.len();
    if found > max {
        let error = ParserError::TooManyTransactions { found, max };
        return Err(ApiError::Validation(error.to_string()));
    }
    let transactions = request.rows.into_iter().map(Into::into).collect();
    to_review(&state, user_id, request.account_id, transactions).await
}

/// Mark what is wrong with each row and which ones look like existing transactions.
async fn to_review(
    state: &AppState,
    user_id: Uuid,
    account_id: Uuid,
    mut transactions: Vec<ParsedTransaction>,
) -> Result<Json<ParseResponse>, ApiError> {
    for transaction in &mut transactions {
        let errors = validate(transaction);
        if !errors.is_empty() {
            transaction.is_valid = false;
            transaction.validation_errors = Some(errors.iter().map(|e| e.to_string()).collect());
        }
    }

    // Check for duplicates against database
    import_service::check_duplicates(&state.db, user_id, account_id, &mut transactions).await?;

    // Calculate summary
    let summary = import_service::calculate_summary(&transactions);

    Ok(Json(ParseResponse {
        success: true,
        data: ParseData {
            account_id,
            transactions,
            summary,
        },
        errors: None,
    }))
}

/// Bulk create transactions using a single multi-row INSERT.
///
/// POST /api/v1/transactions/bulk-create
///
/// # Request
///
/// JSON body with:
/// - `account_id`: UUID of target account
/// - `transactions`: Array of transaction requests
///
/// # Response
///
/// Returns count of created/failed transactions and any errors.
/// The insert is atomic — all transactions succeed or none do.
pub async fn bulk_create_transactions(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Json(request): Json<BulkCreateRequest>,
) -> Result<Json<BulkCreateResponse>, ApiError> {
    let user_id = auth_context.user_id();

    // Verify account belongs to user
    account_service::get_account(&state.db, request.account_id, user_id).await?;

    // Use bulk insert — single multi-row INSERT, atomic
    let created_transactions = transaction_service::bulk_create_transactions(
        &state.db,
        user_id,
        request.account_id,
        request.transactions,
        request.bank_sync_metadata,
    )
    .await?;

    let count = created_transactions.transactions.len();
    let errors = created_transactions.skipped_errors();

    Ok(Json(BulkCreateResponse {
        success: true,
        data: BulkCreateData {
            created: count,
            transfers: created_transactions.transfers,
            failed: 0,
            transactions: created_transactions.transactions,
            errors,
            linked: created_transactions.linked,
            link_errors: created_transactions.link_errors,
            split_sync_job_id: None,
        },
    }))
}
