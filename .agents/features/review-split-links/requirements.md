# Review Split Links Before Saving: Requirements

**GitHub Issue**: [#365](https://github.com/abhijeet-reddy/master-of-coin/issues/365)
**Date**: 2026-12-30
**Status**: Approved by the owner on 2026-12-31

## Summary

Before a transaction with a split is saved, look for the same expense on Splitwise or SplitPro, show
what was found, and let the user choose: link it, create a new entry, or keep it in MOC only.

**Rule: no link is made, and no provider entry is created, without the user having seen it or the
client having stated it.**

## Acceptance Criteria

As in the issue. The design adds:

- [ ] What saving does outside MOC is always visible beside the Save button, because the choices can
      be scrolled out of view.
- [ ] One preview request covers a whole import, not one request per row.
- [ ] Transactions that are not linked today are not moved into the list by the upgrade.

## Out of Scope

- Searching a provider by hand for an expense that is not close to the transaction.
- One SplitPro expense with several payers (#370).

## Dependencies

#363 and #367 (both done). #364 builds on this.

## Decisions

- Nothing found: "Create a new entry" is already picked, and shown before saving (the owner,
  2026-12-31).
- In the import review on phones the Transfer and Split buttons keep their labels and wrap onto a
  second line, as since #377.
