# Import Review: Split a Row with People: Implementation

- [x] `SplitPlan` in `transaction_rules.rs`; creating a transaction moved onto it
- [x] `splits` and `split_group_id` on both imports, `create_rows`, `import_linked`
- [x] `BULK_SYNC` job for file imports, `keep_mismatches`, `sync_error` on bank import items
- [x] Rehearsal and guard for the split rows of a bank import
- [x] Tests: `tests/integration/api/test_split_groups/import_splits.rs`
- [x] `splitForm.ts`, `importSplits.ts`, `SplitPicker`, `BulkSplit`, `SplitFields` row mode
- [x] Tests: `tests/unit/importSplits.test.ts`, `e2e/tests/transactions/import-split.spec.ts`
