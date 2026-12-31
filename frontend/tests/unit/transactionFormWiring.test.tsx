/**
 * Wiring tests for `useTransactionForm`.
 *
 * ⛔ WHY THESE EXIST AND WHY THEY RENDER A COMPONENT.
 *
 * `splitGroups.test.ts` already tests `planSubmit`'s branch by hand-feeding
 * `{ splits: [{ amount: true }] }`. That test passed for the whole life of a money bug,
 * because the only real caller supplied `{}` forever: `formState` is a lazy Proxy and
 * `dirtyFields` is not computed unless something reads it during render. The assertion was
 * fine; the input was fabricated and the branch it proved was unreachable.
 *
 * ⇒ So these tests drive the REAL hook and assert the payload it actually produces. A unit
 * test of `planSubmit` cannot see this defect, by construction.
 */

import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, waitFor } from '@testing-library/react';
import React from 'react';
import { useFieldArray } from 'react-hook-form';

const saved: unknown[] = [];

vi.mock('@/lib/preferences', () => ({
  usePreferences: () => ({ prefs: { default_currency: 'EUR', default_accounts: {} } }),
}));

vi.mock('@/features/transactions/hooks/useTxQueries', () => ({
  useAccounts: () => ({ data: [] }),
}));

// The questions about Splitwise and SplitPro (#365) have their own tests.
vi.mock('@/features/transactions/hooks/useFormLinks', () => ({
  useFormLinks: () => ({
    links: { parts: [], missing: false, changed: [] },
    settle: async () => [],
  }),
}));

vi.mock('@/features/transactions/hooks/useTxMutations', () => ({
  useSaveTransaction: () => ({
    isPending: false,
    mutateAsync: async (payload: unknown) => {
      saved.push(payload);
      return {};
    },
  }),
}));

const { useTransactionForm } = await import(
  '@/features/transactions/hooks/useTransactionForm'
);
const { TxFormMode } = await import('@/features/transactions/forms/transactionForm');

/**
 * The smallest harness that reproduces the dialog's relevant shape: it reads only
 * `formState.errors` during render, exactly as `SplitFields` and `TransactionFormDialog`
 * do. If the subscription in `useTransactionForm` is removed, this harness does NOT read
 * `dirtyFields` anywhere, so the map goes back to `{}` and these tests go red.
 */
function Harness({ groupId, adjust }: { groupId: string; adjust: boolean }) {
  const { form, submit } = useTransactionForm(
    { mode: TxFormMode.Create, tx: undefined } as never,
    () => {}
  );
  const rows = useFieldArray({ control: form.control, name: 'splits' });

  // Mirrors the dialog: errors only. Never dirtyFields.
  const _errors = form.formState.errors;

  React.useEffect(() => {
    // Satisfy the schema so submit actually runs: the defect under test is in the
    // payload, not in validation.
    form.setValue('title', 'Group dinner');
    form.setValue('amount', '100.00');
    form.setValue('account_id', 'acct-1');
    form.setValue('category_id', 'cat-1');
    form.setValue('date', '2026-12-01');
    form.setValue('time', '12:00');
    form.setValue('split_enabled', true);
    form.setValue('split_group_id', groupId);
    // What "Adjust shares" does: copy the server's previewed rows in, marked dirty.
    // Without that click there are no rows at all and the dialog shows the preview
    // read-only, which is the real "nothing was edited" path.
    if (adjust)
      rows.replace([
        { person_id: 'p1', amount: '25.01' },
        { person_id: 'p2', amount: '25.01' },
        { person_id: 'p3', amount: '25.01' },
      ]);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  return (
    <form onSubmit={submit}>
      {rows.fields.map((f, i) => (
        <input key={f.id} data-testid={`row-${i}`} {...form.register(`splits.${i}.amount`)} />
      ))}
      <button type="submit">save</button>
    </form>
  );
}

/**
 * The case that actually needs the subscription: an EXISTING group transaction whose rows
 * come from `defaultValues`, edited without any field-array operation.
 *
 * ⛔ WHY THIS SECOND HARNESS EXISTS. The first one calls `rows.replace(...)`, which is what
 * "Adjust shares" does -- and a field-array operation writes the dirty map EAGERLY, so the
 * map is populated at submit even with no render-time read. That is why the first test
 * passes under the mutation and proves nothing about the subscription. Measured, not
 * assumed: with the subscription removed, run 1 logged `[{"amount":true}]` at submit.
 *
 * Here the rows arrive from the edited transaction, nothing calls replace/append/remove,
 * and the only mutation is a keystroke. With no subscription the map stays `{}` and the
 * edit is silently discarded.
 */
function EditHarness() {
  const tx = {
    id: 't1',
    title: 'Group dinner',
    amount: '-100.02',
    account_id: 'acct-1',
    category_id: 'cat-1',
    date: '2026-12-01T12:00:00Z',
    notes: '',
    split_group_id: 'g1',
    splits: [
      { person_id: 'p1', amount: '25.01' },
      { person_id: 'p2', amount: '25.01' },
      { person_id: 'p3', amount: '25.01' },
    ],
  };
  const { form, submit } = useTransactionForm(
    { mode: TxFormMode.Edit, tx } as never,
    () => {}
  );
  // Mirrors the dialog: errors only, never dirtyFields.
  const _errors = form.formState.errors;
  const values = form.getValues('splits');

  return (
    <form onSubmit={submit}>
      {values.map((_, i) => (
        <input key={i} data-testid={`erow-${i}`} {...form.register(`splits.${i}.amount`)} />
      ))}
      <button type="submit">save</button>
    </form>
  );
}

describe('useTransactionForm submit wiring', () => {
  afterEach(() => {
    saved.length = 0;
    cleanup();
  });

  it('sends a hand edit on the FIRST submit, by value', async () => {
    const { getByTestId, getByText } = render(<Harness groupId="g1" adjust />);

    await waitFor(() => getByTestId('row-0'));
    // 40.00 rather than the 90.00 the review used: shares may not exceed the amount
    // (superRefine in txFormSchema), and 90 + 25.01 + 25.01 > 100 is rejected client-side.
    // 40 + 25.01 + 25.01 = 90.02 is a valid hand edit the server would never derive.
    fireEvent.change(getByTestId('row-0'), { target: { value: '40.00' } });
    fireEvent.click(getByText('save'));

    await waitFor(() => expect(saved.length).toBe(1));
    // ⛔ `splits` lives under `body`, not at the top level. Reading `payload.splits`
    // here makes BOTH tests pass vacuously -- it is undefined at that path whatever the
    // code does. Found by logging the payload keys rather than by trusting the shape.
    const payload = saved[0] as { body: { splits?: Array<{ amount: number }> } };

    // ⛔ ASSERT THE VALUE, NOT THE PRESENCE. A row count of 3 would pass against the
    // server-derived 25.01/25.01/25.01 that the bug produced.
    expect(payload.body.splits).toBeDefined();
    expect(payload.body.splits?.map((s) => s.amount)).toEqual([40, 25.01, 25.01]);
  });

  it('sends an edited share on an EXISTING group transaction, first submit, by value', async () => {
    const { getByTestId, getByText } = render(<EditHarness />);

    await waitFor(() => getByTestId('erow-0'));
    fireEvent.change(getByTestId('erow-0'), { target: { value: '40.00' } });
    fireEvent.click(getByText('save'));

    await waitFor(() => expect(saved.length).toBe(1));
    const payload = saved[0] as { body: { splits?: Array<{ amount: number }> } };

    expect(payload.body.splits?.map((s) => s.amount)).toEqual([40, 25.01, 25.01]);
  });

  it('sends the rows present when splitting is enabled, unedited', async () => {
    // ⛔ THIS TEST ASSERTED THE OPPOSITE UNTIL 2026-12-12 and it was green over a money
    // bug. It checked that picking a group OMITTED `splits` so the server would derive
    // them — and the shipped UI sent `splits: []` on that same flow, because `pickGroup`
    // called `replace([])` and the dirty map read an emptied array as an edit. The harness
    // used `setValue` rather than `pickGroup`, so it never touched the line that broke.
    //
    // The ruling deleted the server's derivation arm, so "omit and let the server decide"
    // is no longer a thing the API supports. Inverted, and pinned by value.
    const { getByTestId, getByText } = render(<Harness groupId="g2" adjust />);

    await waitFor(() => getByTestId('row-0'));
    fireEvent.click(getByText('save'));

    await waitFor(() => expect(saved.length).toBe(1));
    const payload = saved[0] as { body: { splits?: Array<{ amount: number }> } };

    expect(payload.body.splits?.map((s) => s.amount)).toEqual([25.01, 25.01, 25.01]);
  });

  it('⛔ sends an EMPTY splits array when a group is set and no rows exist', async () => {
    // ⛔ `adjust={false}` WAS NEVER EXERCISED. The prop existed, the branch existed, and
    // every call site passed `adjust` -- so the path a reviewer flagged as the dangerous one
    // was dead while a test titled "with no edit at all" rendered the opposite.
    //
    // ⇒ What it pins: a group label with zero rows submits `splits: []`, NOT an omitted key.
    // That is deliberate -- it is how turning splitting off clears rows -- and it is exactly
    // why `SplitFields` must never manufacture an empty array from a group pick, which it
    // used to do for a memberless group. The two behaviours are one keystroke apart and only
    // one of them is wanted, so both are now asserted: this one here, the other in
    // `splitFields.test.tsx`.
    //
    // ⛔ Note what the SERVER does with it: `validate_splits_sum` returns `Ok(())` on an
    // empty slice, so nothing rejects a group-labelled transaction with no rows. The guard
    // against reaching this state is in the client, which is why it is tested at both ends.
    const { getByText, queryByTestId } = render(<Harness groupId="g3" adjust={false} />);

    // No rows exist on this path, so there is no `row-0` to wait for -- which is the point.
    // Wait on the form itself and assert the absence directly.
    await waitFor(() => getByText('save'));
    expect(queryByTestId('row-0')).toBeNull();
    fireEvent.click(getByText('save'));

    await waitFor(() => expect(saved.length).toBe(1));
    const payload = saved[0] as {
      body: { splits?: Array<{ amount: number }>; split_group_id?: string | null };
    };

    expect(payload.body.splits).toEqual([]);
    expect(payload.body.split_group_id).toBe('g3');
  });
});
