# Confirm external writes: requirements

Issue: #114 (backend part: #299)

## Why

Saving a transaction can change what other people see on Splitwise or SplitPro, from actions nobody would call a sync: changing an amount, or switching the split off, which deletes the expense. The user should see that effect and agree to it first.

The owner decided on 2026-12-09 that this covers **every** external action from the UI, not only destructive ones.

## In scope

- [x] Every request from the web app that writes to a split provider: create, update, delete and restore an expense, and move it between groups
- [x] Bank sync and portfolio sync
- [x] The list comes from the code that does the writing, not from a guess about the button that was clicked
- [x] For each expense: what changes, and what each other person owes before and after
- [x] Declining saves nothing

## Out of scope

- API keys, scripts and the iOS Shortcut. They are not asked, and behave as before.
- External reads, including drift detection.
- Scheduled runs: nobody is there to ask. The UI cannot schedule a bulk sync.

## Done when

No path from the UI can reach a provider write that was not on the confirmed list, and that follows from how the list is built, not from somebody checking each path.
