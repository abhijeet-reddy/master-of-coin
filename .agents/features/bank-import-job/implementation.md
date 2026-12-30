# Bank import as a background job — Implementation

**Design**: [design.md](./design.md)
**GitHub Issue**: [#57](https://github.com/abhijeet-reddy/master-of-coin/issues/57)

## Phase 1: Server (#303)

- [x] `BANK_IMPORT` job type, migration, access policies, not schedulable
- [x] `bank_import_service`: start, run in batches with progress, retry
- [x] Routes in `handlers/bank_imports.rs`
- [x] Worker runs the job and starts it early
- [x] `test_bank_import_job.rs`

## Phase 2: Web app (#57)

- [x] The review queues the job and shows its progress
- [x] A message and fresh data when an import finishes, on any page
- [x] Jobs list and job page
- [x] Unit and e2e tests
