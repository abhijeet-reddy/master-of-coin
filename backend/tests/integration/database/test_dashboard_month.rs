//! The dashboard category breakdown covers the current calendar month in the
//! user's time zone (#84), not a rolling 30 days and not a raw UTC month.

use super::common;
use bigdecimal::BigDecimal;
use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use master_of_coin_backend::{
    services::{analytics_service, mock_exchange_rate::MockExchangeRateProvider},
    types::CurrencyCode,
};
use std::str::FromStr;

fn at(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
}

const DUBLIN: Tz = chrono_tz::Europe::Dublin;

#[test]
fn test_month_start_in_time_zone() {
    // Dublin summer (IST, UTC+1): 1 Aug 00:30 local is 31 Jul 23:30 UTC, and
    // August started at 31 Jul 23:00 UTC.
    assert_eq!(
        analytics_service::month_start(at("2026-07-31T23:30:00Z"), DUBLIN),
        at("2026-07-31T23:00:00Z")
    );
    // The same instant in UTC is still July.
    assert_eq!(
        analytics_service::month_start(at("2026-07-31T23:30:00Z"), Tz::UTC),
        at("2026-07-01T00:00:00Z")
    );
    // Dublin winter (GMT): the boundary is UTC midnight.
    assert_eq!(
        analytics_service::month_start(at("2026-12-17T12:00:00Z"), DUBLIN),
        at("2026-12-01T00:00:00Z")
    );
    // The first instant of the month is its own start.
    assert_eq!(
        analytics_service::month_start(at("2026-08-31T23:00:00Z"), DUBLIN),
        at("2026-08-31T23:00:00Z")
    );
}

#[tokio::test]
async fn test_dashboard_breakdown_covers_current_month_in_time_zone() {
    let pool = common::get_test_db_pool();
    let mut conn = pool.get().unwrap();
    let user = common::create_test_user(&mut conn, "moc84").unwrap();
    let _cleanup = common::UserCleanup {
        pool: pool.clone(),
        user_id: user.id,
    };
    let account = common::AccountFactory::new(user.id)
        .currency(CurrencyCode::Eur)
        .build(&mut conn);
    let category = common::CategoryFactory::new(user.id)
        .name("Groceries")
        .build(&mut conn);

    // "Now" is 1 Aug 00:30 in Dublin (31 Jul 23:30 UTC).
    let now = at("2026-07-31T23:30:00Z");
    for (amount, date) in [
        // 1 Aug 00:15 Dublin: this month, must be included.
        ("-40", "2026-07-31T23:15:00Z"),
        // 31 Jul 23:30 Dublin: last month, inside the old 30-day window.
        ("-25", "2026-07-31T22:30:00Z"),
        // 15 Jul: last month, inside the old 30-day window.
        ("-10", "2026-07-15T12:00:00Z"),
    ] {
        common::TransactionFactory::new(user.id, account.id)
            .amount(amount)
            .date(at(date))
            .category_id(category.id)
            .build(&mut conn);
    }
    drop(conn);

    let provider = MockExchangeRateProvider::new();
    let summary = analytics_service::get_dashboard_summary(&pool, user.id, now, DUBLIN, &provider)
        .await
        .unwrap();
    assert_eq!(summary.category_breakdown.len(), 1);
    assert_eq!(
        BigDecimal::from_str(&summary.category_breakdown[0].total).unwrap(),
        BigDecimal::from(40),
        "Only the transaction dated this month (Dublin) counts"
    );
    assert_eq!(summary.top_spending_categories.len(), 1);
    assert_eq!(
        BigDecimal::from_str(&summary.top_spending_categories[0].total).unwrap(),
        BigDecimal::from(40)
    );

    // Read in UTC the same instant is still July, so all three count.
    let summary = analytics_service::get_dashboard_summary(&pool, user.id, now, Tz::UTC, &provider)
        .await
        .unwrap();
    assert_eq!(
        BigDecimal::from_str(&summary.category_breakdown[0].total).unwrap(),
        BigDecimal::from(75)
    );
}
