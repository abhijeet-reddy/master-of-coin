//! Error handling for the API.
//!
//! This module defines the error types used throughout the application and implements
//! conversion to HTTP responses with appropriate status codes and error messages.
//!
//! ## Error Types
//!
//! - [`ApiError::Database`]: Database operation errors (Diesel errors)
//! - [`ApiError::NotFound`]: Resource not found errors (404)
//! - [`ApiError::Unauthorized`]: Authentication/authorization errors (401)
//! - [`ApiError::Validation`]: Input validation errors (422)
//! - [`ApiError::BadRequest`]: Malformed or unsupported requests (400)
//! - [`ApiError::Forbidden`]: Authenticated but not allowed (403)
//! - [`ApiError::Conflict`]: Resource conflict errors (409)
//! - [`ApiError::Internal`]: Internal server errors (500)
//!
//! All errors are automatically logged with appropriate severity levels and
//! converted to JSON responses for the client.

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use tracing::error;

/// API error types with automatic HTTP response conversion
#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("Database error: {0}")]
    Database(#[from] diesel::result::Error),

    #[error("Not found: {0}")]
    NotFound(String),

    #[error("Unauthorized: {0}")]
    Unauthorized(String),

    #[error("Forbidden: {0}")]
    Forbidden(String),

    #[error("Validation error: {0}")]
    Validation(String),

    #[error("Bad request: {0}")]
    BadRequest(String),

    #[error("Conflict: {0}")]
    Conflict(String),

    /// The choices about split links no longer fit what is on the providers. Answered with
    /// a 428 that lists what is there now.
    #[error("Something changed on the split provider since you looked")]
    LinksChanged(Vec<crate::models::split_link::ChangedLink>),

    #[error("Configuration error: {0}")]
    Configuration(String),

    #[error("External service error: {0}")]
    External(String),

    #[error("Internal server error")]
    Internal,

    #[error("Internal server error: {0}")]
    InternalWithMessage(String),
}

impl ApiError {
    /// Say which item of a batch the error is about. Errors whose text is not
    /// shown to the caller are left as they are.
    pub fn about(self, item: &str) -> Self {
        let named = |msg: String| format!("{item}: {msg}");
        match self {
            Self::NotFound(msg) => Self::NotFound(named(msg)),
            Self::Unauthorized(msg) => Self::Unauthorized(named(msg)),
            Self::Validation(msg) => Self::Validation(named(msg)),
            other => other,
        }
    }
}

impl ApiError {
    /// The reason in words for a job's report, which has no HTTP status next to it.
    /// Server faults give `fallback`; their detail belongs in the log.
    pub fn reason_or(&self, fallback: &str) -> String {
        match self {
            Self::NotFound(msg)
            | Self::Unauthorized(msg)
            | Self::Forbidden(msg)
            | Self::Validation(msg)
            | Self::BadRequest(msg)
            | Self::Conflict(msg) => msg.clone(),
            _ => fallback.to_string(),
        }
    }
}

/// Error response structure for JSON responses
#[derive(Debug, Serialize)]
pub struct ErrorResponse {
    pub error: String,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        if let ApiError::LinksChanged(links) = &self {
            let body = serde_json::json!({
                "error": format!("{self}. Nothing was saved yet."),
                "links": links,
            });
            return (StatusCode::PRECONDITION_REQUIRED, Json(body)).into_response();
        }
        let (status, error_message) = match &self {
            ApiError::Database(e) => {
                error!("Database error: {:?}", e);
                match e {
                    diesel::result::Error::NotFound => {
                        (StatusCode::NOT_FOUND, "Resource not found".to_string())
                    }
                    // A unique violation is the caller asking for something that
                    // already exists, not a server fault. Without this arm it fell
                    // through to a 500 "internal database error", which is both the
                    // wrong status and an unhelpful message for an ordinary duplicate.
                    diesel::result::Error::DatabaseError(
                        diesel::result::DatabaseErrorKind::UniqueViolation,
                        _,
                    ) => (StatusCode::CONFLICT, "That already exists".to_string()),
                    // A foreign key violation means the caller referenced something
                    // that is not there; also theirs, not ours.
                    diesel::result::Error::DatabaseError(
                        diesel::result::DatabaseErrorKind::ForeignKeyViolation,
                        _,
                    ) => (
                        StatusCode::BAD_REQUEST,
                        "That references something which does not exist".to_string(),
                    ),
                    _ => (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "An internal database error occurred".to_string(),
                    ),
                }
            }
            ApiError::NotFound(msg) => {
                tracing::warn!("Not found: {}", msg);
                (StatusCode::NOT_FOUND, msg.clone())
            }
            ApiError::Unauthorized(msg) => {
                tracing::warn!("Unauthorized: {}", msg);
                (StatusCode::UNAUTHORIZED, msg.clone())
            }
            ApiError::Forbidden(msg) => {
                tracing::warn!("Forbidden: {}", msg);
                (StatusCode::FORBIDDEN, msg.clone())
            }
            ApiError::Validation(msg) => {
                tracing::warn!("Validation error: {}", msg);
                (StatusCode::UNPROCESSABLE_ENTITY, msg.clone())
            }
            ApiError::BadRequest(msg) => {
                tracing::warn!("Bad request: {}", msg);
                (StatusCode::BAD_REQUEST, msg.clone())
            }
            ApiError::Conflict(msg) => {
                tracing::warn!("Conflict: {}", msg);
                (StatusCode::CONFLICT, msg.clone())
            }
            ApiError::Configuration(msg) => {
                error!("Configuration error: {}", msg);
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("Configuration error: {}", msg),
                )
            }
            ApiError::External(msg) => {
                error!("External service error: {}", msg);
                (StatusCode::BAD_GATEWAY, msg.clone())
            }
            ApiError::Internal | ApiError::LinksChanged(_) => {
                error!("Internal server error");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Internal server error".to_string(),
                )
            }
            ApiError::InternalWithMessage(msg) => {
                error!("Internal server error: {}", msg);
                (StatusCode::INTERNAL_SERVER_ERROR, msg.clone())
            }
        };

        let body = Json(ErrorResponse {
            error: error_message,
        });

        (status, body).into_response()
    }
}

/// Result type alias for API operations
pub type ApiResult<T> = Result<T, ApiError>;
