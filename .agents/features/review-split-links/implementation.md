# Review Split Links Before Saving: Implementation

Each phase is one pull request that leaves `main` working.
Phases 1 and 2 have sub-issues to close; phase 4 closes #365.

## Phase 1: Matching and preview (#422, nothing changes for users)

- [x] `split_matching.rs`: suggest, order, reasons, exact, pre-selected
- [x] `POST /split-matches`, grouped provider reads, 60 s cache
- [x] Tests: 50.00 against 49.97, two exact, other currency, claimed expense, unreachable, 500 rows
      with a counted number of provider reads

## Phase 2: Choices on the server (#424)

A request without `split_links` behaves as before until phase 4, so nothing regresses between.

- [x] Migration, `split_links` on every write, `seen` check, `links` in the 428
- [x] Accepted difference in the sync, the drift check and edits
- [x] Tests: every route in the design's table, changed between review and submit, double submit,
      retry after a lost answer, provider down, existing links after the migration

## Phase 3: Form

- [ ] `LinkChoices`, `useSplitMatches`, `SaveSummary`, choices in the #114 dialog
- [ ] Playwright: create, edit, near match, several, none, provider down, not connected

## Phase 4: Import and Links to review

- [ ] Import review, the list, the alert, the entry on Transactions
- [ ] The sync's own two searches go: nothing links by itself any more
- [ ] API key page: which permissions the preview needs
- [ ] Without a stated choice: Links to review (the change for API clients)
- [ ] `PRINCIPLES.md`, release notes
