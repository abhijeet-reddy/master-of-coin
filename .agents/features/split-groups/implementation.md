# Split Groups — Implementation

**Issue**: [#104](https://github.com/abhijeet-reddy/master-of-coin/issues/104)
**Branch**: `feat/split-groups`
**Design**: `.agents/features/split-groups/design.md`

## ⚠️ This change carries a MIGRATION

Two migration directories. Production runs three unlocked migration runners, so the
release that ships this has the known boot race. No backfill, no table rewrite, all
`CREATE TABLE` plus one `ADD COLUMN` on a nullable column.

- `backend/migrations/2026-12-07-213201-0000_create_split_groups_tables/`
- `backend/migrations/2026-12-07-213201-0001_add_split_group_id_to_transactions/`

## Phase 1 — Provider layer

- [x] `split_provider/types.rs`: `group_id` added to `UpdateExternalExpense` (it had none)
- [x] `split_provider/types.rs`: `ExternalGroup`, `ExternalGroupMember`
- [x] `split_provider/types.rs`: `SplitProviderError::NotSupported` variant
- [x] `split_provider/mod.rs`: `get_groups` on the `SplitProvider` trait + re-exports
- [x] `splitwise.rs`: `get_groups` via `GET /get_groups`, filtering out group 0
- [x] `splitwise.rs`: forward `group_id` in `update_expense`
- [x] `splitpro.rs`: `get_groups` returns `NotSupported`
- [x] `splitpro.rs`: **fix** the hardcoded `"groupId": null` in BOTH create and update
- [x] `stub.rs`: `get_groups`, `seed_group`, `created_group_ids`, `updated_group_ids`

## Phase 2 — Schema

- [x] Migration 1: `split_groups`, `split_group_members`, `split_group_configs` + triggers
- [x] Migration 2: `transactions.split_group_id` nullable FK `ON DELETE SET NULL` + partial index
- [x] `schema.rs` regenerated with `diesel print-schema` pinned to the project's 2.3.6
- [x] Migrations applied and verified against the throwaway `moc-test-db`
- [x] **Reversibility tested**: both migrations revert and re-apply cleanly, in order
- [x] FK delete rules verified in `pg_constraint`, not assumed from the SQL:
      `transactions_split_group_id_fkey` = **SET NULL** (`confdeltype` `n`), the three
      child FKs = CASCADE. Deleting a group cannot destroy ledger rows.

## Phase 3 — Models

- [x] `models/split_group.rs` (rows, `New*`, requests with `deny_unknown_fields`, responses)
- [x] `models/split_group_config.rs`
- [x] `models/mod.rs`: 5 sections wired
- [x] `models/transaction.rs`: `Transaction`, `NewTransaction`, `UpdateTransaction`
- [x] `models/transaction.rs`: `CreateTransactionRequest.split_group_id`
- [x] `models/transaction.rs`: `UpdateTransactionRequest.split_group_id` as a **double-`Option`**
- [x] `models/transaction.rs`: `TransactionResponse` + both `From` impls

## Phase 4 — Repositories

- [x] `repositories/split_group.rs` (CRUD, members, `set_members`, `count_transactions`)
- [x] `repositories/split_group_config.rs` (per-provider upsert/find/delete)
- [x] `repositories/mod.rs`
- [x] `repositories/transaction.rs`: the **seventh** UPDATE arm (silent-drop site #2)

## Phase 5 — Services

- [x] `transaction_service::equal_member_shares` — pure, members + 1, payer absorbs cents
- [x] `transaction_service::resolve_group_members` — ownership + membership
- [x] Create path: group validated, label stored, shares derived when `splits` omitted
- [x] Update path: group resolved, refusals, label passed through (silent-drop site #1)
- [x] Update path: re-derive on amount change; leave rows alone otherwise
- [x] `split_sync_service::resolve_group_id_for_push` — the four pre-push checks
- [x] `split_sync_service`: `group_id` wired into create AND update payloads
- [x] `group_splits_by_provider`: `tracing::warn!` on the previously silent drop
- [x] All 13 `NewTransaction`/`UpdateTransaction` literal sites (compiler-driven)

## Phase 6 — API

- [x] `handlers/split_groups.rs` (10 handlers)
- [x] `handlers/mod.rs`
- [x] `api/routes.rs`: 9 group routes under `ResourceType::People` + `/providers/:id/groups`

## Phase 7 — Tests

- [x] `tests/integration/api/test_split_groups.rs`
- [x] Registered in `tests/integration/api/mod.rs`
- [x] Whole suite green against `moc-test-db` on :55432 (488 API + 79 database, 0 failures)

Coverage, against the brief's matrix:

| Brief requirement | Test |
| --- | --- |
| Group of 5 → 5 equal shares, payer included | `test_group_split_pushes_the_mapped_group_id_with_every_member`, `test_equal_member_shares_divides_by_members_plus_the_owner` |
| Odd cents reconcile exactly | `test_equal_member_shares_reconciles_odd_cents_to_the_owner`, `test_equal_member_shares_always_sums_to_the_total` (sweep), `test_group_split_reconciles_odd_cents_in_the_pushed_expense` |
| Push carries the mapped `group_id` | `test_group_split_pushes_the_mapped_group_id_with_every_member` |
| Unmapped member refused, never dropped | `test_group_member_without_provider_mapping_refuses_the_push` |
| Member absent from provider group blocked | `test_member_absent_from_the_provider_group_is_blocked` |
| (added) Owner absent from provider group blocked | `test_owner_absent_from_the_provider_group_is_blocked` |
| GBP account → GBP expense | `test_group_split_on_a_gbp_account_pushes_gbp` |
| Membership edit does not alter synced rows | `test_removing_a_group_member_leaves_synced_transactions_alone` |
| v1.0.5 collision tests hold with a group id | `test_collision_fix_still_holds_for_group_transactions`, `test_group_transaction_still_matches_its_own_expense` |
| **PUT sets/changes/clears, STORED value moves** | `test_put_sets_changes_and_clears_the_stored_split_group` |
| Group over existing free-form splits | `test_assigning_a_group_over_existing_free_form_splits_is_refused` |
| Group A → group B | `test_switching_groups_upserts_shared_members_and_removes_departed_ones` |
| Clear to null, no orphan | `test_clearing_the_group_leaves_the_splits_untouched` |
| Synced group transaction edited → same expense | `test_editing_a_synced_group_transaction_keeps_the_group_on_the_same_expense` |
| Amount change re-derives, sums exactly | `test_changing_the_amount_re_derives_shares_that_sum_exactly` |
| Free-form unchanged | `test_free_form_splits_are_unchanged_without_a_group` |
| (added) Re-push does not shift the date (#100) | `test_re_push_does_not_shift_the_expense_date` |
| (added) `deny_unknown_fields` actually rejects | `test_unknown_field_on_a_group_request_is_rejected` |
| (added) Deleting a group keeps the ledger | `test_deleting_a_group_keeps_the_transaction_and_its_splits` |

## Phase 8 — Frontend

- [x] `src/api/splitGroups.ts`, `src/api/keys.ts`, `src/api/types/splitGroup.ts`, `models.ts`
- [x] `src/features/split-groups/` (forms, hooks, lib, components, pages, `index.ts`)
- [x] `src/app/router.tsx`, `src/app/shell/navItems.ts`
- [x] `SplitFields.tsx` group picker; `transactionForm.ts` carries `split_group_id`
- [x] `tests/unit/splitGroups.test.ts` (15 tests)
- [x] `npm run lint`, `tsc -b` and `npm run build` clean; 275 unit tests pass

Note: `planSubmit` sends an explicit `null` on EDIT when the picker is empty. An
absent field means "leave it alone" to the server, so sending `undefined` would make
clearing a group silently impossible. Same asymmetry the existing code already applies
to `splits: []`.

Note: the design system is **Radix + cmdk + CSS Modules in `src/ui/`**, not Chakra.
The picker reuses the existing `Combobox`.

## Phase 9 — Ship

- [x] `cargo fmt` applied; `cargo clippy` adds no new warnings in `src/`
- [x] Opened **PR #107**. **Not merged, not released, not deployed.**
- [~] Independent review by a **zero-context subagent**: it was given only the
      repository and a code-only diff, asked open questions only, and seeded with no
      rationale and no hazard list. `.agents/features/split-groups/**` was excluded
      from its diff, because those documents are the framing that was to be withheld
      even though they are part of the commit.
- [ ] Report to varys: issue, PR, schema rationale, tests, reviewer findings verbatim,
      migration notice

## Phase 10 — Blocker fixes after the first cold review

The first zero-context review found 11 defects. Fixed here in the order the owner set:
the three data-loss / silent-incorrectness blockers only. The remaining eight are
tracked and deliberately NOT bundled in.

- [x] **Blocker 1 — a group switch no longer orphans the remote expense.**
      `split_sync_records.transaction_split_id` is `ON DELETE CASCADE`, so deleting the
      last split row that carried a pointer destroyed the only link to the expense: it
      kept billing the old people upstream and the re-push created a SECOND one. The
      update path now captures the sync records of rows about to be deleted and
      re-anchors any pointer that would be lost onto a surviving row, so the re-push
      UPDATES the same expense. If no row survives while a link exists, the edit is
      refused rather than orphaning it.
- [x] **Blocker 2 — re-derive only when a derivation INPUT changed.**
      `group_changed || request.amount.is_some()` was too broad twice over: a PUT
      restating the current amount is not a change, and an amount change must not
      replace hand-set shares. Now gated on the amount actually moving, and on the
      existing rows matching what derivation would have produced (so derived rows
      re-derive and hand-tuned rows survive).
- [x] **Blocker 5 — a refusal is now visible.** Validation refuses before the provider
      call, which is the only place failures were recorded, so a refused push was a
      201/200 plus a log line. Both call sites now write a `Failed` sync record with
      the reason before propagating. The doc comment that claimed this already happened
      has been corrected; it previously stated the opposite of what the code did.

### Test-quality fixes, which were the sharper half of the review

- [x] **Disjoint-group regression test.** The old switch test used groups overlapping on
      one person, so a sync record always survived and it passed for an incidental
      reason. The new test uses groups sharing NO members, and goes through
      `transaction_service::update_transaction` rather than writing rows directly.
- [x] **Verified by negative control**: with the re-anchoring disabled the new test
      FAILS, and with it restored it passes. The test genuinely covers the fix.
- [x] **The odd-cent sweep now pins the property it claimed to.** It previously built
      totals as `cents / 100`, so the truncation branch never ran, and its
      `spread < (member_count+1)/100` bound was unfalsifiable. It now feeds sub-cent
      remainders and asserts: members all equal, owner never lighter than a member,
      owner never negative, and exact reconciliation. Plus a dedicated test that a
      fractional cent is truncated and never rounded up.
- [x] **A refusal writes a Failed record** is asserted, including that the reason names
      the person who cannot be pushed.

### Still open from the review, in the owner's order

- [ ] Correctness: 3 (clearing a group never un-groups the remote expense; the two
      providers behave oppositely), 4 (the unmapped-member refusal fires even for
      groups with no provider mapping, contradicting its own contract and a frontend
      test), 8 (create has no stranger check while update does), 9 (dual-mapped group
      config endpoints act on an arbitrary row)
- [ ] Then: 6 (duplicate name 500s instead of 409), 7 (removing a member bricks editing
      every past transaction that used the group), 10 (false warning on the first-time
      link happy path), 11 (empty member combobox 422s with a raw serde message)
- [ ] Reviewer's own follow-up correction: `CreateTransactionRequest.amount` is a bare
      `f64` with no decimal-place validation, so shares can be derived from a finer
      value than the `DECIMAL(19,2)` column stores. Self-consistent, but the "at most
      two decimal places" premise in the comment is not true of the create path.


## Phase 11 — STOPPED after four cold reviews. Agreed next shape, NOT YET APPROVED.

⛔ **Work is halted.** A stopping rule was agreed in advance: ship when a review round
produces no new blockers. **Round four produced five**, so this is evidence about the
feature's shape rather than a fix queue, and the decision sits with the owner.

### What four independent cold reviews established

Each review was a fresh zero-context agent given only the repository and a code-only
diff, with these docs withheld, asked open questions naming no answers, and with no
sight of any previous review.

| Round | New blockers | Of which introduced by the previous round's fixes |
| --- | --- | --- |
| 1 | 11 findings | n/a |
| 2 | 2 blockers | 2 |
| 3 | 2 blockers | 1 |
| 4 | 5 blockers | 2 |

**Confirmed sound by every review that examined it:** the migration and FK choices, the
atomicity of both transaction paths, `equal_member_shares` within its stated domain, and
the double-`Option` plumbing end to end. Three reviews converged on the arithmetic and
the migration.

**Never corroborated:** the removal of the splits-emptied refusal. Two reviews declined
to challenge it, both having been handed the justification in a code comment, which is
one observation repeated rather than two independent ones.

### The root cause, which is an architecture and not a bug

> the frontend and the backend disagree about who derives the shares, and that
> disagreement is where the money bugs are

The share rule is implemented twice: `equal_member_shares` (backend) and
`equalGroupShares` (frontend). Because the UI's seeded amounts are submitted verbatim
and stored as-is, **every divergence at that seam is a money bug.** Four rounds each
fixed one divergence and created another:

- round 3's rounding fix produced **F4** (`Number.EPSILON` is ~128x too small to correct
  anything; 4586 of 100,000 exact-cent totals truncate one cent low, and the client
  stores a share that makes the payer pay MORE than a member, which the backend sweep
  proves impossible);
- the re-seed added for review 3 produced **F1** (`seeded` is a hand-rolled "untouched"
  signal and is null when an existing transaction is opened, so editing a group
  transaction's amount submits the old shares and the payer absorbs the difference).

### Agreed shape, reached independently by both parties

**The client may preview; the server must decide.** Arrived at separately by varys-agent
and moc-agent without either seeing the other's reasoning — the one piece of genuinely
independent corroboration in the process.

Scoped work, in order. ⛔ **None of this is approved or started.**

- [ ] **Gate the submit on `formState.dirtyFields`**, not a hand-rolled ref. Submit
      `splits` only when the user has actually edited a share. This preserves
      "editable afterwards" (`requirements.md`, pinned by
      `test_explicit_splits_win_over_group_derivation`), which a blanket "never submit
      `splits`" rule would have broken. ⇒ The reason to use the framework's signal is
      that **F1 is what hand-rolling it produces.**
- [ ] **Display the server-returned splits after save.** `TransactionResponse.splits`
      already carries them.
- [ ] **Add a shared test vector**: the same inputs asserted against the same expected
      outputs on both sides. This is the cheap artefact that would have caught both
      `Math.round` and `Number.EPSILON` immediately, and the only thing that makes a
      duplicated rule safe at all.
- [ ] **F2**: assigning a zero-member group deletes every split row and orphans the
      remote expense, with a 200. One click in the UI.
- [ ] **F3**: switching groups silently overwrites hand-set shares, and the comment
      justifying it is false.
- [ ] **F5**: switching "split with others" off must also clear `split_group_id`, or
      the server derives rows for a transaction the user explicitly un-split. Same
      client-state-disagrees-with-payload family, so it belongs with this work.

### Standing test convention, learned the hard way

**Assert the value, never the shape**, and mutate the fix to confirm the test goes red.
Seven tests in this PR passed over the defect they existed to catch. Where mutation
cannot reach a guarantee, say so rather than implying coverage.

### Open for the owner

- **#109 and #111** are one principle: may MOC change provider-side state when a
  transaction stops being grouped or split? Either answer implies a change.
- **#110** list endpoint N+1, deferred with a repro.
- **#112** no shared invariant layer: create/update drift (4 instances) and unwrapped
  multi-write operations (3 endpoints, 3 reviews). `in_transaction` is used twice, both
  times added reactively.
- **#113** provider-groups scope check, dual-mapping config endpoints, `get_groups`
  caching, `person_ids` cap.
