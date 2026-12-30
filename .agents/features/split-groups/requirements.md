# Split Groups — Requirements

**GitHub Issue**: [#104 - Split groups: manage a set of people and pick the group per transaction](https://github.com/abhijeet-reddy/master-of-coin/issues/104)
**Date**: 2026-12-07
**Status**: Approved

## Summary

Splitting a transaction today means naming every person and their shares by hand, every time. The same sets of people recur constantly, so the verbose path is retyped repeatedly and a typo silently changes who owes what. A **split group** is a named set of MOC `people` that can be picked on a transaction instead.

The second, less obvious problem is where the expense lands. `group_id` is hardcoded to `None` at `backend/src/services/split_sync_service.rs:355`, so every expense MOC pushes files into Splitwise's "Non-group expenses" even though 37 Splitwise groups already exist. A MOC group therefore **maps** to a provider group rather than shadowing one: it carries an `external_group_id` per provider, exactly as `person_split_configs` maps a person to an `external_user_id`.

Picking a group still produces ordinary `transaction_splits` rows, equal shares by default and editable afterwards. The group is how the rows get created and where the expense files; it is not a replacement for them. That keeps every existing reader, the reconcile, and the v1.0.5 collision logic working unchanged.

## User Stories

1. As a user, I can create a named group, rename it, delete it, and add or remove members from the people I already have.
2. As a user, I can map a group to the provider group it corresponds to, so the expense appears in that Splitwise group.
3. As a user, I can pick a group on a transaction and get one split row per member, shares equal, including myself as payer.
4. As a user, I can edit the shares afterwards, because a group split is just ordinary split rows.
5. As a user, when a member cannot be pushed to the provider (no mapping, or absent from the provider group), I get a clear refusal before anything syncs rather than a split that silently drops them.
6. As a user, when I change a group's membership, transactions I already synced are left exactly as they were.

## Acceptance Criteria

- [ ] A group can be created, renamed, deleted, and have members added/removed from the UI
- [ ] A group maps to a provider group id per provider, mirroring `person_split_configs`
- [ ] Picking a group on a transaction creates equal-share `transaction_splits` rows **including the payer**
- [ ] Odd-cent totals reconcile exactly to the transaction amount (smaller share to the others)
- [ ] The pushed expense carries the mapped `group_id` and lands in that provider group
- [ ] A member with no provider mapping is refused or reported, never silently dropped
- [ ] A MOC member absent from the mapped provider group is blocked with a clear error before any push
- [ ] A group split on a GBP account still takes `currency_code` from the account
- [ ] Editing a group's membership does not retroactively alter already-synced transactions
- [ ] Free-form (non-group) splits keep working exactly as now; `split_group_id` is nullable

## Scope

| Feature                                        | In Scope | Future |
| ---------------------------------------------- | -------- | ------ |
| Group CRUD + membership (backend and UI)       | ✅       |        |
| Per-provider `external_group_id` mapping       | ✅       |        |
| Equal-share row generation on group pick       | ✅       |        |
| Pre-push validation of membership and mappings | ✅       |        |
| Passing `group_id` through to the provider     | ✅       |        |
| Listing provider groups to pick the mapping from | ✅     |        |
| Unequal default weights per member             |          | ✅     |
| Group-level default category or notes          |          | ✅     |
| Creating the group on the provider (#125)      | ✅       |        |
| Importing a provider group (#326)              | ✅       |        |
| Re-syncing membership after an import          |          | ✅     |

## Out of Scope

- Issue #100 (naive datetime, Splitwise localises by -5h30m) stays deferred and untouched
- Cutting a release or deploying anything; prod stays on 1.0.5 / 4e322bd
- Repairing the existing collision rows (tracked separately on card `acc559d8`)
- Merging the PR

## Dependencies

- Existing `people` + `person_split_configs` mapping, which supplies each member's `external_user_id`
- The provider layer, which already accepts `group_id` (`split_provider/types.rs:51`, forwarded at `splitwise.rs:123`)
- A migration, which matters because prod has the three-unlocked-runner migration boot race

## Open Questions

- SplitPro's API may have no group concept; if so the mapping is Splitwise-only in practice and the
  schema stays provider-generic. Resolved in design.md after measuring `splitpro.rs`.
- Whether to block or merely report a member with no provider mapping. The brief allows either
  ("refuse or report, never silently drop"); design.md picks one and says why.
