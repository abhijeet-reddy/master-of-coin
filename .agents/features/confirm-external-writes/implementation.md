# Confirm external writes: implementation

## Phase 1: backend (#299)

- [x] Recorder, guard and rehearsal
- [x] `X-External-Writes` on every signed-in route
- [x] Bulk sync jobs carry their confirmed writes
- [x] `expense_details` on `PUT /transactions/:id`
- [x] Tests: every endpoint that reaches a provider is listed first and then writes only that

## Phase 2: frontend (#114)

- [ ] The HTTP client asks on every write and resends once confirmed
- [ ] The confirmation dialog
- [ ] One request for a paid-by-others edit
- [ ] Unit and e2e tests
