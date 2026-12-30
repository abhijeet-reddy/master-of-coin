# Split Groups — Design

**GitHub Issue**: [#104](https://github.com/abhijeet-reddy/master-of-coin/issues/104)
**Date**: 2026-12-07
**Status**: Draft
**Requirements**: `.agents/features/split-groups/requirements.md`

## ⚠️ MIGRATION NOTICE — READ FIRST

This feature **requires a database migration** (three new tables plus one new nullable
column on `transactions`). Production runs three unlocked migration runners (server,
worker, and the entrypoint), so a release carrying this migration has a known boot
race. The migration is written to be idempotent-safe under that race (`CREATE TABLE`
only, no data backfill, no column rewrite on a large table), but the release that ships
it must be deployed with that race in mind. Nothing in this PR deploys anything.

## Findings that changed the design

Five things were measured during design that the brief could not have known. Three of
them make parts of the sketch wrong.

### 1. `UpdateExternalExpense` has no `group_id` field, and SplitPro sends `groupId: null`

`backend/src/services/split_provider/types.rs:71-82` — the update payload carries
`description`, `cost`, `date`, `users`, `notes`. **No group.** And
`backend/src/services/split_provider/splitpro.rs:605` hardcodes `"groupId": null` in
`update_expense` (as does `create_expense` at line 475).

Consequence if left alone: an expense created in a Splitwise group and later edited
would be fine on Splitwise (an omitted `group_id` param leaves the group unchanged) but
**would be moved out of its group on every edit on SplitPro**. Since the update path
re-pushes unconditionally, that is one PUT away.

⇒ `group_id` is added to `UpdateExternalExpense` and threaded through both providers.
This is a bug fix the feature makes load-bearing, so it lands here rather than later.

### 2. A member with no provider mapping is dropped silently **and the money moves**

`split_sync_service.rs:217-224`, `group_splits_by_provider`:

```rust
for (split, config_opt) in splits_with_configs {
    if let Some(config) = config_opt {
        grouped.entry(config.split_provider_id).or_insert_with(Vec::new).push((split, config));
    }
}
```

No `else`, no `tracing::warn!`. The unmapped person's split row is dropped, but `cost`
stays the full transaction amount (line 346) while `payer_owed` is computed as
`|amount| - sum(surviving splits)` (lines 717-721). So **the unmapped person's share
silently rolls into the payer's owed share**, the push succeeds, and the record is
written `SyncStatus::Synced`. Four live people (Anaswara, Radhika, Sharina, Snehith)
have no mapping on any provider, so this is reachable today, not theoretical.

⇒ Open question 2 is resolved as **block, not report**. See "Validation" below.

### 3. The payer cannot be a `transaction_splits` row — and the division count is `members + 1`

MOC stores a split row only for the *other* party. The payer's share is never stored;
it is derived at push time as `|transaction.amount| - sum(|split.amount|)`
(`split_sync_service.rs:714-727`), and `validate_splits_sum`
(`models/transaction_split.rs:77-102`) enforces `sum(splits) <= |amount|`. The payer's
external id comes from decrypted provider credentials
(`extract_external_user_id`, line 2701), **not** from `people`/`person_split_configs`.

So "Thai Massaaaaa splits 5 ways, payer included" cannot mean five `transaction_splits`
rows. It means: **the MOC group holds the 4 other people, the owner is an implicit
fifth member, the division is by 5, and 4 rows are stored at 1/5 each** while the
owner's 1/5 is the derived remainder. The pushed Splitwise expense then carries **5
users**, each owing 1/5 — which is the observable the brief actually cares about, and
is what the test asserts.

This is **not** "the group means the others": membership is explicit, the count is
`members.len() + 1`, and the owner is a participant by construction. It also matches
the existing frontend `equalSplits(total, people)`, which divides by `people + 1`
(`frontend/src/features/transactions/lib/ledger.ts:118-129`).

⇒ A MOC group stores only `people` rows. The owner is never a member row. The mapped
provider group must contain the owner's own external id, which is validated.

### 4. The odd-cent rule, as finally decided (it changed mid-build)

**Current rule: the person who logs the transaction pays the LEAST.** Members take the
ceiling of the per-head share and the payer keeps the remainder.

This is the second rule. The first version of this feature implemented the opposite
(payer absorbs the remainder, so the payer paid the most) and pinned it with three
tests, on the basis of a stated rule that the remainder "falls on him". The owner then
clarified: *"let's make the person who logs get the least spend. that should be a
simple rulle"*. So the generator was inverted and every test that asserted the old
direction was inverted with it.

Consequence worth recording: `equalSplits` in `frontend/src/features/transactions/lib/ledger.ts`
was **right all along**, and its doc comment ("so the user never pays more than an
equal share", phrased as if that were merely a side effect) turned out to describe the
owner's actual preference. The backend was the outlier.

Two deliberate differences from `equalSplits` remain:

- **Members stay exactly equal to each other.** `equalSplits` distributes spare pennies
  one at a time, so the others end up a penny apart. Unequal shares among the others
  are harder to explain than a marginally lighter payer. `equalGroupShares` was added
  to the frontend so the picker seeds the same division the server derives, because
  seeded amounts are sent explicitly and stored as-is.
- **The ceiling is used only when it fits.** A bare `ceil` overdraws on small totals:
  1 cent across 8 members would charge them 8 cents against a 1 cent bill and leave the
  payer at **minus 7 cents**. Measured, not assumed, over totals 0.00 to 4.00 at 1 to 8
  members: 84 such cases. So the floor is used when the ceiling would exceed the total.

That fallback has one honest consequence: in that band the payer can be a penny or two
heavier, because you cannot give nine people a penny each out of one penny while
keeping them equal. The boundary is measured and small, and the sweep asserts it as a
bound rather than exempting it silently:

| members | payer can exceed a member only up to |
| --- | --- |
| 2 | 0.01 |
| 4 | **0.11** |
| 6 | 0.29 |
| 8 | 0.55 |

A separate sub-cent consideration: `CreateTransactionRequest.amount` is a bare `f64`
with no decimal-place validation, so a request can carry 1.00999 even though the column
is `DECIMAL(19,2)`. The scaling truncates, so that tail falls to the payer. That is the
safe direction: the alternative bills the others for precision the ledger will not
store.

### 5. There is no Chakra UI in this repo

The brief's frontend hint (and my own prior note) said Chakra v3. `frontend/package.json`
has no `@chakra-ui/*` dependency. The design system is hand-rolled primitives in
`frontend/src/ui/` over Radix UI + cmdk + CSS Modules. The group picker uses the
existing `Combobox` (`frontend/src/ui/Combobox.tsx`), the same primitive the person
picker already uses in `SplitFields.tsx:56-70`.

## Schema

Three tables and one column. Divergences from the brief's sketch are marked ⚠️.

```sql
-- 1. the group itself
CREATE TABLE split_groups (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name VARCHAR(255) NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (user_id, name)                              -- ⚠️ added
);
CREATE INDEX idx_split_groups_user_id ON split_groups(user_id);

-- 2. membership: MOC people only, never the owner
CREATE TABLE split_group_members (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),      -- ⚠️ surrogate key
    split_group_id UUID NOT NULL REFERENCES split_groups(id) ON DELETE CASCADE,
    person_id UUID NOT NULL REFERENCES people(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (split_group_id, person_id)
);
CREATE INDEX idx_split_group_members_group_id ON split_group_members(split_group_id);
CREATE INDEX idx_split_group_members_person_id ON split_group_members(person_id);

-- 3. the provider mapping, mirroring person_split_configs
CREATE TABLE split_group_configs (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    split_group_id UUID NOT NULL REFERENCES split_groups(id) ON DELETE CASCADE,
    split_provider_id UUID NOT NULL REFERENCES split_providers(id) ON DELETE CASCADE,
    external_group_id VARCHAR(255) NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (split_group_id, split_provider_id)          -- ⚠️ see below
);
CREATE INDEX idx_split_group_configs_group_id ON split_group_configs(split_group_id);
CREATE INDEX idx_split_group_configs_provider_id ON split_group_configs(split_provider_id);

-- 4. the label on the transaction
ALTER TABLE transactions ADD COLUMN split_group_id UUID
    REFERENCES split_groups(id) ON DELETE SET NULL;      -- ⚠️ SET NULL, not CASCADE
CREATE INDEX idx_transactions_split_group_id ON transactions(split_group_id);
```

Plus `updated_at` triggers on `split_groups` and `split_group_configs` using the
existing `update_updated_at_column()` function, declared inline the way
`person_split_configs` does it.

### Why these diverge from the sketch

| Divergence | Reason |
| --- | --- |
| `UNIQUE (user_id, name)` on `split_groups` | A picker of two groups both called "Thai Massaaaaa" is unusable, and the owner picks by name. Cheap to enforce, impossible to add later without a cleanup. |
| Surrogate `id` on `split_group_members` instead of a composite PK | Every other table here is UUID-keyed and the repositories/handlers assume `find_by_id`. A composite PK would be the only exception in the schema. |
| `UNIQUE (split_group_id, split_provider_id)`, not `UNIQUE (split_group_id)` | `person_split_configs` is `UNIQUE(person_id)` — one provider per person, full stop. Mirroring that exactly would forbid a group existing on both Splitwise and SplitPro. The push path already groups by provider (`group_splits_by_provider`), so a per-provider mapping is resolved correctly and costs nothing. I believe the `person_split_configs` constraint is the anomaly, but changing it is not this PR. |
| `ON DELETE SET NULL` on `transactions.split_group_id` | `CASCADE` would delete transactions when a group is deleted. That is catastrophic and silent. Deleting a group must orphan the label, never the ledger. |

### What is deliberately NOT stored

- **No share weights.** Equal shares only, generated into ordinary rows and editable
  afterwards. Weights are listed as future scope in requirements.md.
- **No group id on `transaction_splits`.** The label belongs to the transaction, one
  group per transaction. Putting it on the split row would permit a transaction whose
  rows claim two different groups.
- **No `external_group_id` on `transactions`.** It is resolved through
  `split_group_configs` at push time, so re-mapping a group fixes every future push.

## Provider layer

### New trait method

```rust
/// List the groups that exist on the provider, with their members.
async fn get_groups(
    &self,
    credentials: &Value,
) -> Result<Vec<ExternalGroup>, SplitProviderError>;
```

```rust
pub struct ExternalGroup {
    pub external_group_id: String,
    pub name: String,
    pub members: Vec<ExternalGroupMember>,
}

pub struct ExternalGroupMember {
    pub external_user_id: String,
    pub first_name: String,
    pub last_name: String,
}
```

Implementations:

| Provider | Behaviour |
| --- | --- |
| `SplitwiseProvider` | `GET {BASE_URL}/get_groups`, parse `groups[].{id,name,members[]}`. |
| `SplitProProvider` | Returns `Err(SplitProviderError::NotSupported)`. SplitPro's tRPC surface does have `groupId` on `addOrEditExpense`, but no group-listing procedure is called anywhere in this client and I could not verify one exists without hitting the live instance. Resolves open question 1: **the mapping is provider-generic in schema, Splitwise-only in practice.** |
| `StubSplitProvider` | Returns seeded groups via a new `seed_group()`. Required or the integration tests stop compiling. |

Note this diverges from how **friends** are listed: `handlers/split_providers.rs:127`
and `handlers/splitwise_integration.rs:187` both call Splitwise with raw `reqwest`
straight from the handler, bypassing the trait. Groups cannot do that, because
**pre-push validation needs group members inside `SplitSyncService`**, which only
reaches providers through the trait. The handler then reuses the trait method rather
than adding a third raw call site.

### Threading the id through

```rust
// CreateExternalExpense — field already exists, line 51; only the caller changes
group_id: Option<i64>,

// UpdateExternalExpense — NEW field
group_id: Option<i64>,
```

- `split_sync_service.rs:355` `group_id: None, // TODO: Support groups` becomes the
  resolved id.
- `update_splits_group` (line 521) sets the same resolved id.
- Splitwise: `create_expense` already forwards it (line 123); `update_expense` gains
  the same `if let Some(..) { params.push(..) }` block. Omitting the param on update
  leaves the Splitwise group unchanged, which is the correct no-group behaviour.
- SplitPro: both `json!` blocks take the value instead of the literal `null`, so a
  `None` stays `null` (today's behaviour) and a `Some` no longer un-groups on edit.

`external_group_id` is stored as `VARCHAR(255)` for symmetry with `external_user_id`,
and parsed to `i64` at push time. A value that does not parse is a hard error naming
the group, not a silent `None`.

## Share generation

One pure function, so it is testable without a database:

```rust
/// Equal shares for `member_count` other people plus the payer.
///
/// Every member gets `floor(total_cents / (member_count + 1))`; the payer absorbs the
/// remainder, so the shares sum exactly to `total` and the members are equal to each
/// other. The payer's share is never stored (MOC derives it at push time), so this
/// returns `member_count` values.
pub fn equal_member_shares(total: &BigDecimal, member_count: usize) -> Vec<BigDecimal>
```

Examples (`n` = member_count + 1):

| total | members | each member | payer (derived) | sum |
| --- | --- | --- | --- | --- |
| 100.00 | 4 | 20.00 | 20.00 | 100.00 |
| 100.01 | 4 | 20.00 | 20.01 | 100.01 |
| 100.04 | 4 | 20.00 | 20.04 | 100.04 |
| 0.03 | 4 | 0.00 | 0.03 | 0.03 |

The `0.03` row is the degenerate case: shares of zero are stored as `0.00` rows, not
dropped, so membership stays visible and the push still lists every member.

## Validation — block, never report

Resolved from open question 2: **block**. Reporting is not available to us in practice,
because the push is fire-and-forget (`handlers/transactions.rs:241-259` only
`tracing::warn!`s a sync failure), so a "report" would be a log line the owner never
sees while the money silently lands on the payer. Finding 2 above is exactly that
failure mode already in the codebase.

Validation runs in `SplitSyncService` **before** `create_expense`/`update_expense`, and
only when the transaction has a `split_group_id`:

1. Every member of the MOC group has a `person_split_configs` row for this provider.
   Missing ⇒ `ApiError::Validation` naming the people. **No push.**
2. The group has a `split_group_configs` row for this provider. Missing ⇒ the
   transaction is pushed exactly as today, un-grouped. (A group with no mapping is a
   convenience-only group; that is legitimate and must not fail.)
3. The mapped provider group exists and every member's `external_user_id` is in its
   member list. Missing ⇒ `ApiError::Validation` naming the people. **No push.**
4. The owner's own external id (from decrypted credentials) is in the provider group's
   member list. Missing ⇒ `ApiError::Validation`. **No push.** This is the check that
   makes "the payer is a member too" true on the provider side.

Separately, and regardless of groups: `group_splits_by_provider` gains a
`tracing::warn!` on the dropped branch. It stays a silent drop for free-form splits
(changing that is a behaviour change outside this scope) but it stops being invisible.

## Backend request/response changes

### `deny_unknown_fields`

The new request structs carry `#[serde(deny_unknown_fields)]`. The repo has **zero**
occurrences in `backend/src` today, so this is a local, deliberate exception, not a
repo-wide change. Rationale: without it a typo'd field on a group request returns 200
and does nothing.

`CreateTransactionRequest`/`UpdateTransactionRequest` do **not** get
`deny_unknown_fields` — the frontend's `planSubmit` sends `CreateTransactionRequest`
shaped bodies to the update endpoint and adding it there is a breaking change to an
existing contract. They get the field instead, which is the actual fix.

### `split_group_id` on BOTH transaction request structs

```rust
// CreateTransactionRequest
pub split_group_id: Option<Uuid>,

// UpdateTransactionRequest — absent = don't change, null = clear, value = set
#[serde(default, deserialize_with = "deserialize_optional_uuid_field")]
pub split_group_id: Option<Option<Uuid>>,
```

The double-`Option` is the existing house pattern for a clearable field
(`models/person.rs:11-18`, `deserialize_optional_field`). A `Uuid` variant of that
helper is added next to it. Without the double-`Option` there is no way to express
"clear the group" versus "leave it alone", and update case 3 would be untestable.

### Derivation rules

| Payload | Behaviour |
| --- | --- |
| `split_group_id` set, `splits` omitted | Generate equal shares from membership. |
| `split_group_id` set, `splits` present | Honour `splits` verbatim. This is "editable afterwards". |
| `split_group_id` set, `splits: []` | Explicitly no splits. Honoured; the group is a label only. |
| Amount changed, group set, `splits` omitted | **Re-derive** shares from the new amount. |
| Amount changed, group set, `splits` present | Honour `splits`. |
| `split_group_id: null` on update | Clear the label. **Existing split rows are left exactly as they are** — they are ordinary rows and deleting them would be a silent data loss. No sync record is orphaned because nothing is deleted. |

The frontend always sends `splits` on edit (`planSubmit`), so a UI edit never silently
re-derives over a manual adjustment; an API PUT that changes only `amount` does
re-derive, which is what makes update case 6 hold.

### Setting a group on a transaction that already has free-form splits

Update case 1, decided deliberately: **refuse unless the existing rows are consistent
with the group.** If any existing split row belongs to a person who is not a member of
the incoming group, the PUT returns `400` naming those people. If the rows cover only
members, the group is set and the amounts are left alone. Silent replacement is
rejected; so is silently keeping a split for a non-member, which would make the
transaction's group label a lie.

### Group A → group B

Reuses the existing upsert path (`transaction_service.rs:481-512`): rows are upserted
by `person_id`, so people in both groups keep their row **and their split id, therefore
their sync record**; people only in A have their rows deleted, which fires
`on_split_deleted` → `update_splits_group` for the remainder; people only in B get new
rows. No delete-and-recreate, so no orphaned sync record pointing at an expense another
transaction could claim.

## API surface

Routes, each with a People policy in `api/routes.rs`. They reuse
`ResourceType::People` rather than adding a `ResourceType::SplitGroups`, exactly as
`/people/:id/split-config` reuses it. Adding a resource type would require edits in
four places including the api-key emptiness guard
(`services/api_key_service.rs:42-53`), and would silently strip access from every
existing api key, which is a worse outcome than reusing the scope that already governs
the people these groups are made of.

| Method | Path | Handler |
| --- | --- | --- |
| GET | `/split-groups` | `list` |
| POST | `/split-groups` | `create` |
| GET | `/split-groups/:id` | `get` |
| PUT | `/split-groups/:id` | `update` (rename) |
| DELETE | `/split-groups/:id` | `delete` |
| PUT | `/split-groups/:id/members` | `set_members` (whole-set replace) |
| GET | `/split-groups/:id/config` | `get_config` (optional `?split_provider_id=`) |
| PUT | `/split-groups/:id/config` | `set_config` (upsert) |
| DELETE | `/split-groups/:id/config` | `delete_config` (optional `?split_provider_id=`) |
| GET | `/integrations/providers/:id/groups` | `get_provider_groups` (People read, #113) |
| POST | `/split-groups/import` | `import` (People write, #326) |
| POST | `/split-groups/:id/provider-group` | `create_provider_group` (People write, #125) |

`set_members` replaces the whole set in one call rather than exposing
add-one/remove-one endpoints: membership is always edited as a list in the UI, and a
whole-set PUT cannot leave a half-applied edit. `person_ids` is capped at 100 on create
and `set_members` (422 above that), because ownership validation is one query per id.

`get_config` / `delete_config` act on the named provider's mapping when
`split_provider_id` is given. Without it they act on the group's only mapping, and
return 422 when the group is mapped on more than one provider, so an unlink is never
inferred (#113).

Grouped pushes read the provider's groups once per bulk sync run
(`SplitSyncService::for_sync_run`); single pushes always read them fresh (#113).

## Layering

Following the measured house pattern: **handlers call repositories directly; there is
no `person_service.rs`.** So:

- `models/split_group.rs`, `models/split_group_config.rs` — row structs, `New*`,
  request DTOs, response DTOs.
- `repositories/split_group.rs` — CRUD, `list_members`, `set_members`,
  `find_by_transaction`.
- `repositories/split_group_config.rs` — `find_by_group_and_provider`, `upsert_config`,
  `delete_config`.
- `handlers/split_groups.rs` — the ten handlers above, each doing the house ownership
  check (`load, compare user_id, else Forbidden`).
- **No `split_group_service.rs`.** The only real business logic is share generation and
  pre-push validation, and both belong where they are used: share generation in
  `transaction_service`, validation in `split_sync_service`.

Central lists to touch: `models/mod.rs` (5 sections), `repositories/mod.rs`,
`handlers/mod.rs`, `api/routes.rs`, `schema.rs`, and
`tests/integration/api/mod.rs`.

## Frontend

- `src/api/groups.ts` — service functions; `UpdateGroupData` declared in that file, per
  the `api/people.ts` convention.
- `src/api/keys.ts` — a `splitGroups` block beside `people`.
- `src/features/split-groups/{forms,hooks,lib,components,pages}/` mirroring
  `features/people/` exactly, plus an `index.ts` (people has none) exporting the picker
  for the transactions dialog.
- `src/app/router.tsx` — `/split-groups` and `/split-groups/:id` after the people pair.
- `src/app/shell/navItems.ts` — one entry after People.
- `src/features/transactions/components/dialogs/SplitFields.tsx` — a group `Combobox`
  as the first child of `styles.section`. On pick: `replace()` the field array from the
  group's members, then seed the amounts. Because the rows come from a set, the
  duplicate-person `superRefine` in `forms/transactionForm.ts:71-91` cannot fire from a
  group pick, but it is re-checked in tests.
- `src/features/transactions/forms/transactionForm.ts` — `split_group_id` in the schema
  and in `planSubmit`'s body.

The frontend seeds rows for responsiveness; **the backend is the authority** and
re-derives when `splits` is omitted. The two must agree on the member count, which is
why the backend generator is a pure function with its own tests.

## Issue #100 (naive datetime) — MEASURED: a re-push does not move the date

The brief's hazard (b) was that group support makes `update_expense` run far more often
and that `update_expense` carries the same naive-datetime defect as create, so changing
a group could silently shift an expense onto the wrong calendar day. **Measured, and
that specific fear does not hold.**

| | create | update |
| --- | --- | --- |
| Splitwise | `splitwise.rs:118` `date.format("%Y-%m-%dT%H:%M:%S")` | `splitwise.rs:~213` `date.format("%Y-%m-%dT%H:%M:%S")` |
| SplitPro | `splitpro.rs:479` `"%Y-%m-%dT%H:%M:%S%.3fZ"` | `splitpro.rs:~592` `"%Y-%m-%dT%H:%M:%S%.3fZ"` |

The format strings are **byte-for-byte identical** between create and update in both
providers, applied to the same `DateTime<Utc>` value (`transaction.date`). So a re-push
re-sends exactly the string the create sent. **A re-push is idempotent with respect to
the date and cannot shift the calendar day.** The day moves only if the PUT actually
changed `transactions.date`, or if Splitwise's own interpretation of the offset-less
string changed.

So: **#100 is not made worse, and it is not made load-bearing.** It is exercised more
often, which raises the value of fixing it, but group support does not depend on it and
does not add a new way for it to bite. The defect itself — Splitwise localising an
offset-less string — is equally present on create today and stays untouched here.

One update-only date hazard does exist in SplitPro and is worth recording even though
it is unreachable today: when `request.date` is `None`, `update_expense` falls back to
`existing.date`, a raw string from SplitPro's own serialization that is not guaranteed
to match the expected shape, and hands it to the SuperJSON date encoder.
`split_sync_service.rs:524` always passes `date: Some(transaction.date)`, so the branch
is dead — but any future partial-update path would walk into it. Not fixed here; noted.

## The update path — the three places `split_group_id` would be silently dropped

Confirmed: **zero occurrences of `deny_unknown_fields` in `backend/src`**, so today a PUT
carrying `split_group_id` returns 200 and discards it. Worse, adding the field to the
DTO is not sufficient — there are three independent drop sites, and only the third is
caught by the compiler:

1. **`transaction_service.rs:403-415`** — a hand-written `UpdateTransaction { .. }`
   literal copying DTO fields one by one. Add the field to the DTO but forget this line
   and the value is parsed from JSON and thrown away. **No compile error.** Highest risk.
2. **`repositories/transaction.rs:463-540`** — six separate `if let Some(x) = ..` UPDATE
   statements, one per column (there is no `AsChangeset`). A missing seventh arm drops
   the value at the DB boundary. **No compile error.**
3. **`NewTransaction`** — 13 struct-literal construction sites across 9 services. Adding
   the field here **does** break the build at every one of them, which is the desired
   behaviour; they all get `None` except the two inbound sites in `split_sync_service`.

`Transaction` itself must gain the field or the build fails at the default-select call
sites (`transactions::table.find(id).first::<Transaction>()`), so the read path cannot
silently omit it. `drift_detection_service.rs:157-169` uses an explicit 11-column tuple
select and is therefore **silently unaffected** — drift stays blind to groups, which is
correct for now and is called out so it is a decision rather than an oversight.

The test that catches all three: a PUT that **sets, changes and clears**
`split_group_id`, asserting the **stored** value moved each time by reading it back.

### `splits: []` orphans the upstream expense — and the new column is the only pointer left

A PUT with `splits: []` hard-deletes every `transaction_splits` row; each one's
`split_sync_records` row cascades away (`ON DELETE CASCADE`); `sync_on_update` then sees
no splits and returns `"no_splits"`. The external expense survives upstream with **no
local record of its `external_expense_id`**. This is independent of groups and is not
fixed here, but it is why `split_group_id` lives on `transactions` and not on
`transaction_splits`: the label has to outlive the split rows.

### `sync_skipped` — corrected count, same conclusion

The brief said 12 references, zero branches. Measured: **11 references in `backend/src`**
(12 counting the migration, 16 counting tests), and **zero branches** — every one is a
declaration, a field copy, or a struct-literal initialiser. There is no
`if split.sync_skipped`, no `.filter(sync_skipped.eq(..))`, no `match`. The column is
write-only. Confirmed: **do not depend on it.** Note also
`transaction_service.rs:498` hard-codes `sync_skipped: false` on the update path, so a
split row re-created by a PUT loses the flag anyway.

## Open questions — resolved

1. **Does SplitPro have groups?** Not reachably. `get_groups` returns `NotSupported`
   for SplitPro; the schema stays provider-generic so this is a one-line change if a
   procedure turns up.
2. **Block or report an unmapped member?** **Block.** See Validation; "report" is
   indistinguishable from silence on a fire-and-forget push.

## Importing a provider group (#326)

`services/split_group_import_service.rs`, in one database transaction.

- **Nobody is matched by the server.** The request holds a choice for every remote member except the user: `link` to a person, `create` one, or `leave_out`. A member without a choice is refused by name, so someone who joined while the dialog was open is not dropped silently.
- **A stored person link is never moved.** It decides who past and future expenses name.
- **The web app suggests, the user confirms.** A person with the same full name, or whose name is the member's first name, is preselected and marked as matched by name. Ambiguous names are not guessed (`lib/importModel.ts`).
- A provider group that a split group is linked to already is refused.

It is one-shot. What changes afterwards is shown, not applied: `GET /integrations/providers/:id/groups` says which people and split groups each remote group is linked to, and `lib/groupDrift.ts` compares. Each side keeps its own name; the link is by id.

## Creating the group on the provider (#125)

`SplitSyncService::create_provider_group`, because every provider write goes through that service. The recorder lists it for the confirmation (`create_group`), and the guard lets only that group through.

- Everyone must be linked to the provider. The web app shows who is not under the menu item, and the server refuses it by name.
- **A second group is never created.** Friends see each one. It runs under the split group's lock; a group there with the same name and the same people is refused with "link to it instead"; and after a lost answer the groups are read again, where one that fits must be the one just created.
- SplitPro answers `NotSupported`, as it does for listing.
