// @generated automatically by Diesel CLI.

pub mod sql_types {
    #[derive(diesel::query_builder::QueryId, Clone, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "account_type"))]
    pub struct AccountType;

    #[derive(diesel::query_builder::QueryId, Clone, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "api_key_status"))]
    pub struct ApiKeyStatus;

    #[derive(diesel::query_builder::QueryId, Clone, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "bank_provider_type"))]
    pub struct BankProviderType;

    #[derive(diesel::query_builder::QueryId, Clone, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "budget_period"))]
    pub struct BudgetPeriod;

    #[derive(diesel::query_builder::QueryId, Clone, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "currency_code"))]
    pub struct CurrencyCode;

    #[derive(diesel::query_builder::QueryId, Clone, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "investment_provider_type"))]
    pub struct InvestmentProviderType;

    #[derive(diesel::query_builder::QueryId, Clone, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "job_status"))]
    pub struct JobStatus;

    #[derive(diesel::query_builder::QueryId, Clone, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "job_type"))]
    pub struct JobType;

    #[derive(diesel::query_builder::QueryId, Clone, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "split_provider_type"))]
    pub struct SplitProviderType;
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::AccountType;
    use super::sql_types::CurrencyCode;

    accounts (id) {
        id -> Uuid,
        user_id -> Uuid,
        #[max_length = 255]
        name -> Varchar,
        #[sql_name = "type"]
        type_ -> AccountType,
        currency -> CurrencyCode,
        notes -> Nullable<Text>,
        created_at -> Timestamptz,
        updated_at -> Timestamptz,
        archived_at -> Nullable<Timestamptz>,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::ApiKeyStatus;

    api_keys (id) {
        id -> Uuid,
        user_id -> Uuid,
        #[max_length = 255]
        name -> Varchar,
        #[max_length = 255]
        key_hash -> Varchar,
        #[max_length = 20]
        key_prefix -> Varchar,
        scopes -> Jsonb,
        status -> ApiKeyStatus,
        expires_at -> Nullable<Timestamptz>,
        last_used_at -> Nullable<Timestamptz>,
        created_at -> Timestamptz,
        updated_at -> Timestamptz,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::JobType;
    use super::sql_types::JobStatus;

    background_jobs (id) {
        id -> Uuid,
        user_id -> Uuid,
        job_type -> JobType,
        status -> JobStatus,
        previous_job_id -> Nullable<Uuid>,
        input -> Nullable<Jsonb>,
        result -> Nullable<Jsonb>,
        error -> Nullable<Text>,
        created_at -> Timestamptz,
        started_at -> Nullable<Timestamptz>,
        completed_at -> Nullable<Timestamptz>,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::BankProviderType;

    bank_providers (id) {
        id -> Uuid,
        user_id -> Uuid,
        account_id -> Uuid,
        provider_type -> BankProviderType,
        credentials -> Jsonb,
        #[max_length = 255]
        external_account_id -> Nullable<Varchar>,
        is_active -> Bool,
        last_sync_at -> Nullable<Timestamptz>,
        created_at -> Timestamptz,
        updated_at -> Timestamptz,
        disconnected_at -> Nullable<Timestamptz>,
        credentials_version -> Int4,
        consent_expires_at -> Nullable<Timestamptz>,
    }
}

diesel::table! {
    bank_sync_records (id) {
        id -> Uuid,
        bank_provider_id -> Uuid,
        #[max_length = 255]
        external_transaction_id -> Varchar,
        transaction_id -> Nullable<Uuid>,
        imported_at -> Timestamptz,
    }
}

diesel::table! {
    bank_sync_superseded_links (transaction_id) {
        transaction_id -> Uuid,
        bank_sync_record_id -> Uuid,
        superseded_at -> Timestamptz,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::BudgetPeriod;

    budget_ranges (id) {
        id -> Uuid,
        budget_id -> Uuid,
        limit_amount -> Numeric,
        period -> BudgetPeriod,
        start_date -> Date,
        end_date -> Nullable<Date>,
        created_at -> Timestamptz,
        updated_at -> Timestamptz,
    }
}

diesel::table! {
    budgets (id) {
        id -> Uuid,
        user_id -> Uuid,
        #[max_length = 255]
        name -> Varchar,
        filters -> Jsonb,
        created_at -> Timestamptz,
        updated_at -> Timestamptz,
    }
}

diesel::table! {
    categories (id) {
        id -> Uuid,
        user_id -> Uuid,
        #[max_length = 255]
        name -> Varchar,
        #[max_length = 50]
        icon -> Nullable<Varchar>,
        #[max_length = 7]
        color -> Nullable<Varchar>,
        parent_id -> Nullable<Uuid>,
        created_at -> Timestamptz,
        updated_at -> Timestamptz,
        is_excluded_from_analysis -> Bool,
    }
}

diesel::table! {
    debt_transaction_metadata (id) {
        id -> Uuid,
        transaction_id -> Uuid,
        payer_person_id -> Uuid,
        created_at -> Timestamptz,
        total_cost -> Numeric,
        expense_participants -> Nullable<Jsonb>,
    }
}

diesel::table! {
    csv_layouts (user_id, header_key) {
        user_id -> Uuid,
        header -> Text,
        header_key -> Text,
        picks -> Jsonb,
        updated_at -> Timestamptz,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::SplitProviderType;

    ignored_drift_items (id) {
        id -> Uuid,
        user_id -> Uuid,
        transaction_id -> Nullable<Uuid>,
        provider_type -> Nullable<SplitProviderType>,
        #[max_length = 255]
        external_expense_id -> Nullable<Varchar>,
        difference -> Text,
        created_at -> Timestamptz,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::InvestmentProviderType;

    investment_providers (id) {
        id -> Uuid,
        user_id -> Uuid,
        account_id -> Uuid,
        provider_type -> InvestmentProviderType,
        credentials -> Jsonb,
        is_active -> Bool,
        created_at -> Timestamptz,
        updated_at -> Timestamptz,
        external_account_ref -> Nullable<Text>,
        product -> Nullable<Text>,
        units_read_at -> Nullable<Timestamptz>,
        read_problem -> Nullable<Text>,
    }
}

diesel::table! {
    people (id) {
        id -> Uuid,
        user_id -> Uuid,
        #[max_length = 255]
        name -> Varchar,
        #[max_length = 255]
        email -> Nullable<Varchar>,
        #[max_length = 50]
        phone -> Nullable<Varchar>,
        notes -> Nullable<Text>,
        created_at -> Timestamptz,
        updated_at -> Timestamptz,
    }
}

diesel::table! {
    person_split_configs (id) {
        id -> Uuid,
        person_id -> Uuid,
        split_provider_id -> Uuid,
        #[max_length = 255]
        external_user_id -> Varchar,
        created_at -> Timestamptz,
        updated_at -> Timestamptz,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::JobType;

    schedules (id) {
        id -> Uuid,
        user_id -> Uuid,
        name -> Text,
        job_type -> JobType,
        cron_expr -> Text,
        parameters -> Nullable<Jsonb>,
        is_active -> Bool,
        next_run_at -> Nullable<Timestamptz>,
        last_run_at -> Nullable<Timestamptz>,
        created_at -> Timestamptz,
        updated_at -> Timestamptz,
    }
}

diesel::table! {
    split_group_configs (id) {
        id -> Uuid,
        split_group_id -> Uuid,
        split_provider_id -> Uuid,
        #[max_length = 255]
        external_group_id -> Varchar,
        created_at -> Timestamptz,
        updated_at -> Timestamptz,
    }
}

diesel::table! {
    split_group_members (id) {
        id -> Uuid,
        split_group_id -> Uuid,
        person_id -> Uuid,
        created_at -> Timestamptz,
    }
}

diesel::table! {
    split_groups (id) {
        id -> Uuid,
        user_id -> Uuid,
        #[max_length = 255]
        name -> Varchar,
        created_at -> Timestamptz,
        updated_at -> Timestamptz,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::SplitProviderType;

    split_providers (id) {
        id -> Uuid,
        user_id -> Uuid,
        provider_type -> SplitProviderType,
        credentials -> Jsonb,
        is_active -> Bool,
        created_at -> Timestamptz,
        updated_at -> Timestamptz,
    }
}

diesel::table! {
    split_link_reviews (id) {
        id -> Uuid,
        user_id -> Uuid,
        transaction_id -> Uuid,
        split_provider_id -> Uuid,
        choice -> Nullable<Jsonb>,
        #[max_length = 20]
        reason -> Varchar,
        detail -> Nullable<Text>,
        attempted -> Bool,
        created_at -> Timestamptz,
    }
}

diesel::table! {
    split_sync_records (id) {
        id -> Uuid,
        transaction_split_id -> Nullable<Uuid>,
        split_provider_id -> Uuid,
        #[max_length = 255]
        external_expense_id -> Nullable<Varchar>,
        #[max_length = 20]
        sync_status -> Varchar,
        last_sync_at -> Nullable<Timestamptz>,
        last_error -> Nullable<Text>,
        retry_count -> Int4,
        created_at -> Timestamptz,
        updated_at -> Timestamptz,
        released_transaction_id -> Nullable<Uuid>,
        #[max_length = 255]
        external_group_id -> Nullable<Varchar>,
        create_unconfirmed -> Bool,
        unconfirmed_create -> Nullable<Jsonb>,
    }
}

diesel::table! {
    transaction_idempotency_keys (user_id, idempotency_key) {
        user_id -> Uuid,
        #[max_length = 255]
        idempotency_key -> Varchar,
        transaction_id -> Uuid,
        created_at -> Timestamptz,
    }
}

diesel::table! {
    payments (transaction_id) {
        transaction_id -> Uuid,
        person_id -> Nullable<Uuid>,
    }
}

diesel::table! {
    transaction_parts (id) {
        id -> Uuid,
        transaction_id -> Uuid,
        category_id -> Nullable<Uuid>,
        amount -> Numeric,
        #[max_length = 255]
        note -> Nullable<Varchar>,
        position -> Int4,
    }
}

diesel::table! {
    transaction_splits (id) {
        id -> Uuid,
        transaction_id -> Uuid,
        person_id -> Uuid,
        amount -> Numeric,
        created_at -> Timestamptz,
        updated_at -> Timestamptz,
        sync_skipped -> Bool,
    }
}

diesel::table! {
    transactions (id) {
        id -> Uuid,
        user_id -> Uuid,
        account_id -> Uuid,
        category_id -> Nullable<Uuid>,
        #[max_length = 255]
        title -> Varchar,
        amount -> Numeric,
        date -> Timestamptz,
        notes -> Nullable<Text>,
        created_at -> Timestamptz,
        updated_at -> Timestamptz,
        is_deleted -> Bool,
        deleted_at -> Nullable<Timestamptz>,
        split_group_id -> Nullable<Uuid>,
    }
}

diesel::table! {
    transfers (id) {
        id -> Uuid,
        from_transaction_id -> Uuid,
        to_transaction_id -> Uuid,
        exchange_rate -> Numeric,
        created_at -> Timestamptz,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::CurrencyCode;

    user_default_accounts (user_id, currency) {
        user_id -> Uuid,
        currency -> CurrencyCode,
        account_id -> Uuid,
        created_at -> Timestamptz,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::CurrencyCode;

    user_preferences (user_id) {
        user_id -> Uuid,
        default_currency -> CurrencyCode,
        #[max_length = 16]
        date_format -> Varchar,
        #[max_length = 16]
        number_locale -> Varchar,
        week_start -> Int2,
        created_at -> Timestamptz,
        updated_at -> Timestamptz,
    }
}

diesel::table! {
    users (id) {
        id -> Uuid,
        #[max_length = 50]
        username -> Varchar,
        #[max_length = 255]
        email -> Varchar,
        #[max_length = 255]
        password_hash -> Varchar,
        #[max_length = 255]
        name -> Varchar,
        created_at -> Timestamptz,
        updated_at -> Timestamptz,
    }
}

diesel::table! {
    use diesel::sql_types::*;

    account_value_periods (id) {
        id -> Uuid,
        account_id -> Uuid,
        method -> Text,
        starts_on -> Date,
        opening_balance -> Numeric,
        created_at -> Timestamptz,
    }
}

diesel::table! {
    use diesel::sql_types::*;

    holding_changes (id) {
        id -> Uuid,
        period_id -> Uuid,
        holding_id -> Nullable<Uuid>,
        day -> Date,
        kind -> Text,
        units -> Numeric,
        cash_amount -> Numeric,
        #[max_length = 500]
        note -> Nullable<Varchar>,
        created_at -> Timestamptz,
        vest_id -> Nullable<Uuid>,
    }
}

diesel::table! {
    vests (id) {
        id -> Uuid,
        holding_id -> Uuid,
        #[max_length = 100]
        grant_name -> Nullable<Varchar>,
        day -> Date,
        units -> Numeric,
        status -> Text,
        ask_again_on -> Nullable<Date>,
        answered_at -> Nullable<Timestamptz>,
        created_at -> Timestamptz,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::CurrencyCode;

    holdings (id) {
        id -> Uuid,
        period_id -> Uuid,
        #[max_length = 32]
        symbol -> Varchar,
        #[max_length = 16]
        exchange -> Varchar,
        #[max_length = 255]
        name -> Varchar,
        kind -> Text,
        currency -> CurrencyCode,
        quoted_in_pence -> Bool,
        rate -> Numeric,
        rate_day -> Date,
        created_at -> Timestamptz,
        average_price -> Nullable<Numeric>,
    }
}

diesel::table! {
    use diesel::sql_types::*;

    zerodha_connections (user_id) {
        user_id -> Uuid,
        app_key -> Nullable<Text>,
        new_app_key -> Nullable<Text>,
        session -> Nullable<Text>,
        session_ends_at -> Nullable<Timestamptz>,
        client_id -> Nullable<Text>,
        created_at -> Timestamptz,
        updated_at -> Timestamptz,
    }
}

diesel::table! {
    use diesel::sql_types::*;

    market_prices (user_id, symbol, exchange, day) {
        user_id -> Uuid,
        #[max_length = 32]
        symbol -> Varchar,
        #[max_length = 16]
        exchange -> Varchar,
        day -> Date,
        price -> Numeric,
        source -> Text,
    }
}

diesel::table! {
    use diesel::sql_types::*;

    price_checks (user_id, symbol, exchange) {
        user_id -> Uuid,
        #[max_length = 32]
        symbol -> Varchar,
        #[max_length = 16]
        exchange -> Varchar,
        checked_at -> Timestamptz,
        error -> Nullable<Text>,
    }
}

diesel::table! {
    use diesel::sql_types::*;

    price_source_keys (user_id, source) {
        user_id -> Uuid,
        source -> Text,
        encrypted_key -> Text,
        created_at -> Timestamptz,
    }
}

diesel::joinable!(account_value_periods -> accounts (account_id));
diesel::joinable!(holding_changes -> account_value_periods (period_id));
diesel::joinable!(holding_changes -> holdings (holding_id));
diesel::joinable!(holdings -> account_value_periods (period_id));
diesel::joinable!(vests -> holdings (holding_id));
diesel::joinable!(market_prices -> users (user_id));
diesel::joinable!(price_checks -> users (user_id));
diesel::joinable!(price_source_keys -> users (user_id));
diesel::joinable!(accounts -> users (user_id));
diesel::joinable!(api_keys -> users (user_id));
diesel::joinable!(background_jobs -> users (user_id));
diesel::joinable!(bank_providers -> accounts (account_id));
diesel::joinable!(bank_providers -> users (user_id));
diesel::joinable!(bank_sync_records -> bank_providers (bank_provider_id));
diesel::joinable!(bank_sync_records -> transactions (transaction_id));
diesel::joinable!(bank_sync_superseded_links -> bank_sync_records (bank_sync_record_id));
diesel::joinable!(bank_sync_superseded_links -> transactions (transaction_id));
diesel::joinable!(budget_ranges -> budgets (budget_id));
diesel::joinable!(budgets -> users (user_id));
diesel::joinable!(categories -> users (user_id));
diesel::joinable!(debt_transaction_metadata -> people (payer_person_id));
diesel::joinable!(debt_transaction_metadata -> transactions (transaction_id));
diesel::joinable!(csv_layouts -> users (user_id));
diesel::joinable!(ignored_drift_items -> transactions (transaction_id));
diesel::joinable!(ignored_drift_items -> users (user_id));
diesel::joinable!(investment_providers -> accounts (account_id));
diesel::joinable!(investment_providers -> users (user_id));
diesel::joinable!(payments -> people (person_id));
diesel::joinable!(payments -> transactions (transaction_id));
diesel::joinable!(people -> users (user_id));
diesel::joinable!(person_split_configs -> people (person_id));
diesel::joinable!(person_split_configs -> split_providers (split_provider_id));
diesel::joinable!(schedules -> users (user_id));
diesel::joinable!(split_group_configs -> split_groups (split_group_id));
diesel::joinable!(split_group_configs -> split_providers (split_provider_id));
diesel::joinable!(split_group_members -> people (person_id));
diesel::joinable!(split_group_members -> split_groups (split_group_id));
diesel::joinable!(split_groups -> users (user_id));
diesel::joinable!(split_link_reviews -> split_providers (split_provider_id));
diesel::joinable!(split_link_reviews -> transactions (transaction_id));
diesel::joinable!(split_link_reviews -> users (user_id));
diesel::joinable!(split_providers -> users (user_id));
diesel::joinable!(split_sync_records -> split_providers (split_provider_id));
diesel::joinable!(split_sync_records -> transaction_splits (transaction_split_id));
diesel::joinable!(transaction_idempotency_keys -> transactions (transaction_id));
diesel::joinable!(transaction_idempotency_keys -> users (user_id));
diesel::joinable!(transaction_parts -> categories (category_id));
diesel::joinable!(transaction_parts -> transactions (transaction_id));
diesel::joinable!(transaction_splits -> people (person_id));
diesel::joinable!(zerodha_connections -> users (user_id));
diesel::joinable!(transaction_splits -> transactions (transaction_id));
diesel::joinable!(transactions -> accounts (account_id));
diesel::joinable!(transactions -> categories (category_id));
diesel::joinable!(transactions -> split_groups (split_group_id));
diesel::joinable!(transactions -> users (user_id));
diesel::joinable!(user_default_accounts -> accounts (account_id));
diesel::joinable!(user_default_accounts -> users (user_id));
diesel::joinable!(user_preferences -> users (user_id));

diesel::allow_tables_to_appear_in_same_query!(
    account_value_periods,
    holding_changes,
    holdings,
    vests,
    market_prices,
    price_checks,
    price_source_keys,
    accounts,
    api_keys,
    background_jobs,
    bank_providers,
    bank_sync_records,
    bank_sync_superseded_links,
    budget_ranges,
    budgets,
    categories,
    debt_transaction_metadata,
    csv_layouts,
    ignored_drift_items,
    investment_providers,
    payments,
    people,
    person_split_configs,
    schedules,
    split_group_configs,
    split_group_members,
    split_groups,
    split_link_reviews,
    split_providers,
    split_sync_records,
    transaction_idempotency_keys,
    transaction_parts,
    transaction_splits,
    transactions,
    transfers,
    user_default_accounts,
    user_preferences,
    users,
    zerodha_connections,
);
