# Bank Import: Link to an Existing Transaction — Implementation

- [x] `import_service`: `load_existing`, `compare_existing`, `find_bank_matches`
- [x] `GET /bank-providers/sync/:job_id/matches`
- [x] `import_linked` takes `links`; `LinkRefusal`; `point_record` shared with imports
- [x] `BankSyncMetadata.links`, `BulkCreateData.linked` and `link_errors`
- [x] Tests: `tests/integration/api/test_bank_links.rs`, `test_bank_reconnect.rs` (next sync)
- [x] `MatchPicker`, `RowChoice` state, submit label, result step
- [x] Tests: `tests/unit/bankImportMatches.test.ts`
