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
