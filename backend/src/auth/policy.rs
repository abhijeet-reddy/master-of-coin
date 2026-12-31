//! Access policies: who may call a route, and which API key permissions it needs.
//!
//! Every route declares exactly one [`Policy`] when it is registered (see
//! `api::route_table`). Signed-in sessions satisfy every policy; policies only
//! restrict API keys.

use crate::{
    auth::context::AuthContext,
    errors::ApiError,
    models::{OperationType, ResourceType},
    types::JobType,
};

/// One API key permission: an operation on a resource. Write does not include read.
pub type Scope = (ResourceType, OperationType);

/// Who may call a route.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    /// No sign-in.
    Public,
    /// Any valid API key or session.
    AnyKey,
    /// Signed-in session only. Every API key gets 403, whatever its permissions.
    SessionOnly,
    /// A session, or an API key holding ALL of these permissions.
    Scopes(&'static [Scope]),
}

use OperationType::{Read, Write};
use ResourceType::{Accounts, Budgets, Categories, People, Transactions};

pub const TRANSACTIONS_READ: Policy = Policy::Scopes(&[(Transactions, Read)]);
pub const TRANSACTIONS_WRITE: Policy = Policy::Scopes(&[(Transactions, Write)]);
pub const ACCOUNTS_READ: Policy = Policy::Scopes(&[(Accounts, Read)]);
pub const ACCOUNTS_WRITE: Policy = Policy::Scopes(&[(Accounts, Write)]);
pub const BUDGETS_READ: Policy = Policy::Scopes(&[(Budgets, Read)]);
pub const BUDGETS_WRITE: Policy = Policy::Scopes(&[(Budgets, Write)]);
pub const CATEGORIES_READ: Policy = Policy::Scopes(&[(Categories, Read)]);
pub const CATEGORIES_WRITE: Policy = Policy::Scopes(&[(Categories, Write)]);
pub const PEOPLE_READ: Policy = Policy::Scopes(&[(People, Read)]);
pub const PEOPLE_WRITE: Policy = Policy::Scopes(&[(People, Write)]);

/// The dashboard returns net worth, recent transactions, budgets and debts.
pub const DASHBOARD_READ: Policy = Policy::Scopes(&[
    (Accounts, Read),
    (Transactions, Read),
    (Budgets, Read),
    (People, Read),
]);

/// Comparing a person's balance in detail names the transactions behind a difference.
pub const COMPARE_BALANCE: Policy = Policy::Scopes(&[(People, Read), (Transactions, Read)]);

/// Expenses like a split are shown with what everyone on them paid and owes.
pub const MATCH_SPLITS: Policy = Policy::Scopes(&[(Transactions, Read), (People, Read)]);

impl Policy {
    /// Check a signed-in caller against this policy.
    ///
    /// # Errors
    ///
    /// [`ApiError::Forbidden`] naming every permission the API key lacks, or saying a
    /// session is needed.
    pub fn check(&self, auth: &AuthContext) -> Result<(), ApiError> {
        match self {
            Policy::Public | Policy::AnyKey => Ok(()),
            Policy::SessionOnly => auth.require_session(),
            Policy::Scopes(scopes) => require_scopes(auth, scopes),
        }
    }
}

/// Require every one of `scopes`. Sessions always pass.
fn require_scopes(auth: &AuthContext, scopes: &[Scope]) -> Result<(), ApiError> {
    let missing: Vec<String> = scopes
        .iter()
        .filter(|(resource, operation)| !auth.has_permission(*resource, *operation))
        .map(|(resource, operation)| format!("{:?} access to {:?}", operation, resource))
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    Err(ApiError::Forbidden(format!(
        "Insufficient permissions: {} required",
        missing.join(", ")
    )))
}

/// What a caller needs to see jobs and schedules of a type, on top of the route's own
/// policy. `/jobs` and `/schedules` serve every job type, so the type decides the rest.
///
/// Portfolio and price jobs report account values, so they match `GET /portfolio-sync/:job_id`.
pub fn job_type_read_policy(job_type: JobType) -> Policy {
    match job_type {
        JobType::PortfolioSync | JobType::PriceRefresh => ACCOUNTS_READ,
        JobType::DriftDetection | JobType::BulkSync | JobType::BankSync | JobType::BankImport => {
            TRANSACTIONS_READ
        }
    }
}

/// What a caller needs to start a job of a type through a schedule, on top of the
/// route's own policy. Matches the route that starts the same job directly, so a
/// schedule is never a way around it.
pub fn job_type_start_policy(job_type: JobType) -> Policy {
    match job_type {
        JobType::PortfolioSync | JobType::BankSync | JobType::PriceRefresh => ACCOUNTS_WRITE,
        JobType::DriftDetection | JobType::BulkSync | JobType::BankImport => TRANSACTIONS_WRITE,
    }
}

/// Every job type the caller may see.
pub fn visible_job_types(auth: &AuthContext) -> Vec<JobType> {
    [
        JobType::DriftDetection,
        JobType::BulkSync,
        JobType::PortfolioSync,
        JobType::BankSync,
        JobType::BankImport,
        JobType::PriceRefresh,
    ]
    .into_iter()
    .filter(|job_type| job_type_read_policy(*job_type).check(auth).is_ok())
    .collect()
}
