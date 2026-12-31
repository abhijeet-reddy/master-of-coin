# Payment Type: Implementation

Each phase is one pull request that leaves `main` working. Phase 1 has its own sub-issue; phase 2 closes #364.

## Phase 1: Server (#440)

- [x] `payments` table, and the migration for money in that is split in full
- [x] `payment` on create, update and every transaction response
- [x] `check_payment` in `transaction_rules.rs`, on both write paths and on a pull
- [x] Income, spending and budget queries leave payments out; a payment is never uncategorised
- [x] `is_between_people` in `split_comparison.rs`: sync, drift check, pull, preview and Links to review
- [x] Imports: money in that is split in full becomes a payment
- [x] Tests: `test_payments.rs`, `test_split_groups/payments.rs`

## Phase 2: Web app (#364)

- [ ] Payment in the form: one person, several, or on someone's behalf
- [ ] Suggested amounts, balance before and after
- [ ] Mark as payment in the row menu and the drawer
- [ ] Ledger, drawer and detail page
- [ ] Unit tests and Playwright, at phone and desktop widths
