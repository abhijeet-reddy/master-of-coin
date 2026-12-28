# Bank Import: Link to an Existing Transaction — Requirements

## Summary

A transaction added by hand, by CSV or as one side of a transfer is unknown to bank sync,
which only recognises its own external ids. The bank row shows as new and importing it makes
a duplicate (#183). When the review opens, look for transactions the user already has and ask:
link, import as new, or skip.

## Acceptance Criteria

- [x] Linking creates no transaction, leaves balances unchanged, and the next sync shows the
      row as imported. Title, category, notes, splits and transfer are untouched.
- [x] A transfer leg on the account can be linked and stays in its transfer.
- [x] One transaction cannot be linked to two bank rows, including two rows in one submit.
- [x] Two genuine same-day, same-amount payments can both be imported.
- [x] Nothing is linked or imported without a choice; an undecided row is left out.
- [x] A match a few days apart is offered but labelled as weaker. The CSV rule is unchanged.
- [x] Several candidates are listed and the user picks one.

## Out of Scope

- Importing in a background job with progress (#57).
- Offering to link CSV rows: a CSV row has no bank id to link.
