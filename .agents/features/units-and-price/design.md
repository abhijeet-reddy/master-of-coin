# Units and market price: Design

**Requirements**: [requirements.md](./requirements.md)
**GitHub Issue**: [#379](https://github.com/abhijeet-reddy/master-of-coin/issues/379)
**Date**: 2026-12-31
**Status**: Approved with changes on 31 Dec 2026. Built in two parts: units and price (#418), then vesting (#379)

## 0. The owner's decisions

They win wherever an older line disagrees.

1. US stocks are the main use and must work first. European listings are secondary.
2. Vest reminders stay inside the app.
3. Two parts: units and price, then vesting.
4. The vest confirmation also asks for the **cash in the account now**: a new total, shown next
   to the recorded one, never estimated, saved together with the shares or not at all.
5. The account form says "Sync from a provider" with a provider picker. The key fields and
   notes belong to the chosen provider (`ProviderFields.tsx`).

## 1. Main decision: the value is worked out, never booked

Today a balance is the sum of the account's transactions, so "Update value" and the
Trading 212 sync book an adjustment each time. Doing that daily for prices would fill the
ledger and count as income or spending.

An account valued by units has no adjustment transactions. Its value on any day D is

    units held on D x latest stored price on or before D, converted to the account currency
    + cash on D

- **Units on D** come from dated unit changes, so a back-dated correction fixes the history.
- **Prices** are stored once per symbol and day.
- **Cash on D** is the starting cash, plus the account's own transactions (transfers in and
  out), plus the cash side of unit changes.
- Currency conversion uses the current rate for every day, as net worth history already does.
  The rate is stored on the holding, so a missing rate keeps the last one instead of failing.

Balances are read through `repositories::account::{calculate_balance, balances_by_account}`,
and history through `account_daily_sums_since` + `net_worth_series`. The new rule goes behind
those, so the accounts list, summary, net worth and dashboard agree without their own copy.
`repositories/unit_value.rs` owns the formula.

### Switching method

`account_value_periods` records which method applies from which day, with an opening
balance. Before the switch the history is still the sum of transactions; after it, the new
rule. Switching away stores the last value as the new period's opening balance. No
transaction is booked in either direction, and no history is lost.

## 2. Price source

| Source | Free plan | Covers | Licence | Use |
| --- | --- | --- | --- | --- |
| EODHD | 20 calls a day | Stocks and funds worldwide, crypto, daily close, 1 year back | Private use; storing allowed; no sharing with others | **Main source** |
| Alpha Vantage | 25 calls a day | Stocks, funds, crypto | Personal, non-commercial | **Fallback**, optional second key |
| Tiingo | 1,000 a day | US stocks, funds, crypto | Free plan forbids storing any price | Rejected |
| Twelve Data | 800 a day | 3 markets | Free plan is for non-display use | Rejected |
| CoinGecko | 10,000 a month | Crypto | Discourages storing; must show "Powered by" | Rejected, EODHD covers crypto |
| Yahoo, Stooq | none | | Unofficial | Rejected |

Terms and prices read on 31 Dec 2026.

- **The key belongs to the user**, added once in Settings, Integrations, and encrypted like
  the Trading 212 key. EODHD doesn't allow one account to be shared, so it can't be a server
  setting used by everyone.
- **Stored prices are kept per user** for the same reason.
- One call per symbol per day. The first call for a symbol also fetches the past year, so
  the chart starts full. "Refresh prices" skips symbols whose latest close is stored, and
  says so when the day's calls are used up.
- When both sources fail, the last price stays and is marked old. The user can type a price,
  which is used until a newer market price arrives.
- A price is **old** when its day is more than 4 days back for stocks and funds (a long
  weekend), or 2 days for crypto.
- Prices are stored as the market quotes them. London quotes in pence (GBX): the holding knows,
  and `Instrument::unit_price` divides by 100 when the value is worked out.
- A row dated today is still moving (coins trade all day), so it is not stored.
- The web app rehearses every write first (#114). A rehearsal never asks a price source.
- Search runs on request, not while typing, because each one uses a lookup. When a plan has no
  search, what was typed is read as a symbol.

**Checked** on 31 Dec 2026 with EODHD's public demo key, through the running app: a year of
daily closes for AMZN.US, VTI.US and BTC-USD.CC, and a refusal for an unknown symbol.
**Not verified**, because the demo key refuses them: search, and European listings.

## 3. Database

PR 1

- `account_value_periods`: account_id, method (`LEDGER`, `UNITS`), starts_on, opening_balance.
  An account without a row is the sum of its transactions, as before; synced and hand-entered
  accounts are both `LEDGER`.
- `holdings`: period_id, symbol, exchange, name, kind (`STOCK`, `FUND`, `CRYPTO`), currency,
  quoted_in_pence, and the last exchange rate with its day.
- `holding_changes`: period_id, holding_id (null for cash), day, kind (`START`, `BUY`, `SELL`,
  `CORRECTION`, `CASH`), units, cash_amount, note.
- `market_prices`: user_id, symbol, exchange, day, price, source (`EODHD`, `ALPHA_VANTAGE`,
  `USER`). Primary key (user_id, symbol, exchange, day).
- `price_checks`: when a symbol was last asked for, and why it failed.
- `price_source_keys`: user_id, source, encrypted key.

PR 2

- `vests`: id, holding_id, grant_name, day, units, status (`SCHEDULED`, `RECEIVED`,
  `NOT_VESTED`), ask_again_on, answered_at. The units received are on its unit change.
- `holding_changes` gets the kind `VEST` and a unique `vest_id`. Confirming locks the account,
  checks the vest is still scheduled, and writes the status, the units and the new cash total
  in one database transaction. A second answer gets a 409 and changes nothing.
- A holding can start with 0 units, for a grant of which nothing has vested yet.
- Leaving units x price ends the schedule. The user is told before switching.

## 4. API

| Method | Path | Purpose |
| --- | --- | --- |
| PUT | `/accounts/:id/value-method` | Switch method, with starting holdings and cash |
| GET | `/accounts/:id/holdings` | Units, price, its day and source, old flag, value, cash |
| POST | `/accounts/:id/holdings` | Add a holding |
| POST | `/accounts/:id/holding-changes` | Units bought, sold or corrected, or a new cash total |
| DELETE | `/holdings/:id` | Remove a holding added by mistake |
| PUT | `/holdings/:id/price` | Type a price |
| GET | `/accounts/:id/value-history` | Daily values for the chart |
| POST | `/accounts/:id/prices/refresh` | Refresh now |
| GET | `/instruments/search?q=` | Find a symbol |
| GET | `/instruments/price` | Its latest price, before saving |
| GET | `/instruments/value` | What typed units, price and cash add up to |
| GET | `/price-sources` | The sources, and which have a key |
| PUT, DELETE | `/price-sources/:source` | The user's key |
| PUT | `/holdings/:id/vests` | Every vest still to come; one left out is removed |
| POST | `/vests/:id/answer` | Received (with the number and the cash now), not yet (with a day), didn't vest |
| GET | `/vests/due` | What the warnings show |

All money is calculated by the server (principle 4). Every route uses the Accounts permission;
the two `GET`s that use up lookups need Write. `POST /accounts` takes an optional `units`, so
the account and its first holding are created together or not at all. The vests still to come
are part of `GET /accounts/:id/holdings`.

`PUT /accounts/:id/balance` and connecting Trading 212 are refused with a reason while the
account is valued by units.

## 5. Background job

A `PRICE_REFRESH` job type, queued by the worker once a day from 06:00 UTC, after the US close,
for each user with an account valued by units. It is listed under Jobs with the symbols updated
and failed. The worker needs `EXCHANGE_RATE_API_KEY` to refresh exchange rates too; without it
prices still refresh and the last rate is used.

## 6. Frontend

Prototype screens, all on the existing components:

- **Account form**: "How is its value set?" for the Investment type.
- **Account page**: balance with the price date, value history, Holdings (with cash),
  Unvested, Unit changes, then the ledger, which holds transfers only. The cash row has
  "Correct cash".
- **Accounts page**: the card's foot shows the price date or "Old price".
- **Vests to confirm**: a banner on the accounts and account pages, one line per missed
  vest, and an alert in the status strip on every page.

### Notification

The status strip already shows alerts on every page, so the smallest useful notification is
a "Vests to confirm" alert there plus the banners. It is seen the next time the app is
opened. Email or push would need a new delivery service; it stays a separate issue.

## 7. Tests

- Value formula: the 525.00 case, another currency, back-dated change, cash side of a sale.
- Failed fetch keeps the price and sets the old flag; no path returns 0 for a known holding.
- Income, spending and the transaction list are identical before and after a price move.
- Net worth, summary, list and account page return the same balance.
- Switching each way keeps earlier history and doesn't move today's value.
- Existing investment sync and "Update value" suites stay green unchanged.
- Vest confirmed twice in parallel applies once; "not yet" and "didn't vest" add nothing.
- End to end: create, refresh, sell, confirm 11 of 20, at phone and desktop widths.
