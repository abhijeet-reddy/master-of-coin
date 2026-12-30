# Ignore drift items: requirements

**GitHub issue**: [#41](https://github.com/abhijeet-reddy/master-of-coin/issues/41). The rest of it is in
[drift-ui](../drift-ui/requirements.md), [sync-api](../sync-api/requirements.md) and
[scheduled-sync](../scheduled-sync/requirements.md).

## Problem

A drift check that runs on a schedule reports the same difference every time, also one the user has
decided to live with. The only answers were push and pull.

## Requirements

- [x] Ignore one or many items of a drift report, from any of its groups
- [x] An ignored item is left out of every drift report and count, past and future
- [x] It is reported again when an amount, a currency or a share changes on either side
- [x] See what is ignored, and stop ignoring it
- [x] The sync wizard leaves ignored items out
- [x] Nothing is sent to a provider

## Out of scope

- Rules, such as ignoring every expense with one person or in one group
