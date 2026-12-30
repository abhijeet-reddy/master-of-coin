# Bank import as a background job — Requirements

**GitHub Issue**: [#57 - Bank sync: Improve transaction import with background job and duplicate handling](https://github.com/abhijeet-reddy/master-of-coin/issues/57)
**Date**: 2026-12-30
**Status**: In Progress

## Summary

Importing the reviewed rows of a bank sync ran inside one API request, with no sign of progress and
no way to tell what was imported when the request timed out. It becomes a background job with
progress, a result for every row and a retry. Duplicates were already handled (#141, #58, #183) and
the job keeps those rules.

## Acceptance Criteria

- [x] Reviewed rows are imported by a `BANK_IMPORT` job
- [x] Rows that are already imported are skipped, also on a retry or a double submit
- [x] A row that can't be saved fails alone, with its reason
- [x] Retry sends only the rows that did not go through
- [x] A queued import starts within seconds
- [ ] The review shows progress and can be closed while the import runs
- [ ] The Jobs pages show the import's progress and the outcome of every row

## Out of Scope

- CSV import. It has no bank link, so repeating a job could create rows twice.
- Scheduling an import: it needs a review first.
