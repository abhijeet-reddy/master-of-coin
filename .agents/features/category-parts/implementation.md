# Divide One Payment into Several Categories: Implementation

- [x] `transaction_parts` table, model and repository
- [x] `PartPlan`, `ensure_parts_fit`, `keep_divided`, `attach`
- [x] Create, update, debt transactions; refusal on imports and transfers
- [x] Provider pull and background sync keep the parts
- [x] Budgets, analytics, `category_id` and `has_parts` filters
- [x] Tests: `tests/integration/api/test_category_parts.rs`, `test_split_groups/pull.rs`
- [x] `PartFields` in the transaction form, parts in the ledger, detail, trash and dashboard
- [x] Categories and budgets pages count parts
- [x] Tests: `tests/unit/categoryParts.test.ts`, `e2e/tests/transactions/category-parts.spec.ts`
