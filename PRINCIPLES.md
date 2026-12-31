# Principles

These are the owner's product decisions about how Master of Coin behaves. They are not
style guidance and not engineering lessons. Each one is recorded with the verbatim quote
and the date that established it, so that every line here traces to a decision somebody
actually made rather than to a preference somebody inferred.

Treat them as settled. If you believe one of them is wrong, raise it and get it changed
here first. Do not work around it in code.

## The test for anything added to this file

**Can the codebase obey it?**

If the subject of the sentence is an agent, a human, or a workflow rather than the
software, it does not belong in this repository. A misfiled operational rule reads as a
software requirement: someone finds it here, reasonably treats it as unimplemented, and
goes and builds a feature nobody asked for. The value of this file is that every line is
something the code must obey.

Anything proposed that cannot be traced to a quote goes in the "Proposed" section at the
bottom, clearly separated, not mixed in with the four below.

---

## 1. Master of Coin and the split provider are always in sync

> "yes, moc should always keep split in sync. let's log some core principles/ideology in a
> file on the repo and add this to it. MOC and split should always be in sync. if I update,
> delete a transaction it should reflect on split as well"

2026-12-09

Master of Coin is allowed to change state on the split provider (Splitwise, SplitPro), and
is expected to. Updating a transaction updates the corresponding expense. Removing the
split deletes it. Moving a transaction out of a group moves the expense out of that group.
The local ledger is not permitted to quietly disagree with the remote one.

**No link is made, and no entry is added, that the user has not seen or the client has not
stated.** A split the user keeps in Master of Coin only, or has not answered yet, is not out
of sync: it is listed in Links to review until it is answered. A difference the user accepted
by linking is not out of sync either, until an amount or a share changes on either side.

> "let's go with A and rest looks good."

2026-12-31, on the design of
[#365](https://github.com/abhijeet-reddy/master-of-coin/issues/365)

### Corollary, which is code and is load-bearing

"Always in sync" must never be read as "fire the remote change optimistically". The
provider holds data that other people can see, so a half-applied local edit that has
already reached the provider is not a ledger bug, it is a bug that destroys other people's
data.

1. **The provider-side destructive call fires only after the local change has committed
   successfully.** Never from inside a refused edit, never from a partially applied one,
   and never from the same best-effort path as the local writes.
2. **A failed provider call leaves Master of Coin correct and the divergence visible.**
   Write a failed sync record carrying the reason. Never swallow it, and never retry it
   blindly into a second delete.

## 2. Equal split is the default, and it is never surfaced as a question

> "default is always equal split"

> "Don't bring it up again and again"

2026-08-12

When a transaction is split, the shares are equal unless the user has deliberately changed
them. The user is not asked to pick a split method, not asked to confirm the default, and
not prompted again on the next transaction. Equal shares are computed and applied; editing
them afterwards is available to anyone who wants it and offered to nobody.

## 3. The person who logs the transaction pays the least

> "let's make the person who logs get the least spend. that should be a simple rulle"

2026-12-07

When an amount does not divide evenly, the leftover cents do not land on the logger. Every
other member takes the larger share and the logger keeps the remainder, so the logger is
never the one paying the extra cent.

**This replaced an earlier rule** under which the smaller half went to the other person.
That earlier rule is retired. Rows written before 2026-12-07 may still show the old
distribution; that is history, not precedent, and it is not a reason to reinstate it.

## 4. The UI views, the backend calculates

> "all the calculation should be done by backend, UI should only do the viewing part."

2026-12-08

Shares, totals and balances are derived on the server. The frontend displays what the
server returns and sends back what the user typed. It does not compute money.

The reason this is a principle rather than a preference: when both sides derive the same
figure, they eventually derive it differently, and the difference is money. One
implementation, server-side, is the only arrangement in which the number the user is shown
and the number that gets stored cannot disagree.

---

## Proposed, not yet the owner's

Nothing currently. Items here would be principles somebody thinks are missing but cannot
cite him on. They carry no authority until they move up with a quote.
