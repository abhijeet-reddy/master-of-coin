# Divide One Payment into Several Categories: Design

## Data

One new table, `transaction_parts`. Existing rows are not touched. A transaction has no parts, or
two or more that add up to its amount. While it has parts its own `category_id` is NULL, so
`COALESCE(p.category_id, t.category_id)` is the category in every report, for both kinds.

Deleting a category sets it to NULL on a part, as on a whole transaction. The trash keeps the
parts, because it only marks the transaction; deleting for good removes them.

## Decisions

**Shared spending.** What others owe comes off every part in proportion to its size, in whole
cents. Each part takes the rounded running total less the one before, so the parts always add up
to exactly what the whole transaction counts for. `PARTS_OF_T` in
`repositories/transaction_part.rs` is the only place that computes it. The web app reads
`user_share`.

**The amount changes.** Never rescaled.

- By hand: the new parts must come with the new amount, or it is a 422.
- Provider pull: refused with the reason. Change the amount and its parts here first.
- Background sync of a bill someone else paid: the transaction is left as it is.

**Older clients.** `category_id` of a divided transaction is that of its largest part. Sending the
same value back keeps the parts. A different value is refused, because it isn't clear which part is
meant.

**Lists filtered by category.** A transaction is found if any part matches. `matched` says what the
matching parts add up to, and the totals of the list count that.

**Transfers.** Refused both ways: parts on a transfer, and a transfer made from a divided
transaction.

**Exports.** The app has none.

## Where the rules are

| Piece | Role |
| --- | --- |
| `services/transaction_parts.rs` | `PartPlan` checks and writes parts. `ensure_parts_fit` guards every change of an amount. `attach` fills in responses |
| `repositories/transaction_part.rs` | The SQL shared by budgets, analytics and responses |
| `forms/partsForm.ts` | Form fields and rules, what is left to assign |
| `lib/parts.ts` | Names for the ledger, and what a row counts for |
