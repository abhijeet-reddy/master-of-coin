# Zerodha accounts: Design

**GitHub Issue**: [#425](https://github.com/abhijeet-reddy/master-of-coin/issues/425)
**Date**: 2026-12-31
**Status**: Built with recorded and documented answers. Not checked with a real account yet, see section 7

## 1. Main decision: a sign-in reads units, prices do the rest

A Zerodha session ends at 6 AM in India every day and only the user can start another. So a
sign-in stores the exact units, and the daily price refresh (#418) values them. The user
signs in again only after buying or selling.

A Zerodha account is therefore an account valued by units
([units-and-price](../units-and-price/design.md)): `account_value_periods`, `holdings`,
`holding_changes` and `market_prices` as they are. No transaction is booked, and there is no
second formula for the value.

- The first read starts the account's units period. Later reads add a `CORRECTION` for each
  holding whose units changed.
- Uninvested money is left out. Money moved into the account counts as cash until the next
  read, which finds what it was spent on and sets the cash back to 0.
- The units can't be changed by hand while the account is connected. A price can be typed.
- Disconnecting keeps the units, which can be changed by hand from then on.

## 2. One connection per user

A new session ends the previous one of the same API key, so Kite and Coin share one.

| Table | What |
| --- | --- |
| `zerodha_connections` | One row per user: the encrypted key and secret, a new key not signed in with yet, the encrypted session and its end, the client ID |
| `investment_providers` | One row per account as before, plus `product` (`KITE` or `COIN`), `units_read_at` and `read_problem` |

- Every sign-in reads all connected accounts.
- A new key replaces the stored one only after a sign-in with it worked.
- `external_account_ref` is `KITE:<client>` or `COIN:<client>`, so the check of #390 allows
  one of each and refuses a second one.
- Signing in as another client than the connected accounts belong to is refused.
- A database trigger deletes the connection with its last account.

## 3. Signing in

1. `POST /investment-providers/zerodha/sign-in` checks the account and answers with
   `login_url`. If today's session still works, it reads the units at once and `login_url`
   is null.
2. The user signs in on Zerodha's page. The password and the second factor never reach us.
3. `GET /investment-providers/zerodha/callback` (public) reads the encrypted `state` from
   `redirect_params`, exchanges the one-time token, and reads the units.
4. It redirects to `/accounts/<id>?zerodha=<outcome>`. The web app has the words for each
   outcome (`zerodhaConnect.ts`).

The state is encrypted and authenticated, names Zerodha, and lasts 15 minutes. The request
log leaves out the query of every callback, because it holds a token.

## 4. Read calls only

The key could also place orders. `services/zerodha/kite.rs` has no general way to send a
request: only the token exchange, `GET /portfolio/holdings` and `GET /mf/holdings`.

## 5. Units and prices

- **Shares:** `quantity + t1_quantity + collateral_quantity`. Shares bought with borrowed
  money (`mtf`) are left out, because the loan is not in the answer.
- **Funds:** `quantity + pledged_quantity`, added up over folios.
- Shares are stored by ISIN, which stays when a share moves to another trading series.

| Price | Source | Notes |
| --- | --- | --- |
| Shares, ETFs | Daily files of the NSE and the BSE | Free, no key, ISIN in every row. The exchange the share is listed on first, then the other |
| Funds | AMFI's `NAVAll.txt` | Free, no key, by ISIN |
| Right after a read | Zerodha's last price | The next closing price replaces it |
| Nothing else | The average price paid | Always marked as old |

EODHD, the source of #418, is not used for these. Its NSE and BSE coverage on the free plan
could not be confirmed, and it takes one of 20 daily calls per share, while one exchange file
covers them all. The BSE answers a day without a file with a web page and status 200, so the
content is checked, not the status.

A share without any price is left out and named in `read_problem`. It is never shown as 0.

## 6. An ended session is not a failure

The portfolio sync reports `sign_in_needed`, which counts as neither synced nor failed. The
account page says when the units were read and offers the sign-in.

## 7. To check with a real account

- Does `/portfolio/holdings` return `last_price` on the free plan? If not, the closing price
  of the exchange is used.
- Do settled, recently bought and pledged shares add up as in section 5?
- Does `/mf/holdings` leave pledged units out of `quantity`, and does it list funds held
  outside demat?
