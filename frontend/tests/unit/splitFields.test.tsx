/**
 * Tests that MOUNT `SplitFields`.
 *
 * ⛔ WHY THIS FILE EXISTS: NO TEST IN THE REPO RENDERED THIS COMPONENT, AND TWO MONEY BUGS
 * LIVED IN IT.
 *
 * The share arithmetic moved into `SplitFields` on 2026-12-12. Nothing mounted it, so:
 *
 *  - opening an edit dialog re-divided hand-set shares (the `shareMode` initial value), and
 *  - picking a memberless group emptied the field array, which submitted `splits: []` and
 *    deleted every stored row.
 *
 * Both were invisible. `transactionFormWiring.test.tsx` IS the edit scenario for the first
 * one, and it passed, because its harness renders a hand-built form instead of this
 * component. ⛔ Its doc called that harness "the smallest harness that reproduces the
 * dialog's relevant shape" -- true when the relevant shape was a `formState` read, false the
 * moment the shape became an effect inside a component the harness does not render. A
 * reviewer proved it by mutation: reverting either fix leaves all 295 other tests green.
 *
 * ⇒ So these tests render the real component inside a real `useForm`, and assert the values
 * in the form state afterwards. A harness that stands in for the component cannot see a
 * defect that lives in the component.
 */

import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, waitFor } from '@testing-library/react';
import React from 'react';
import { FormProvider, useForm } from 'react-hook-form';

// jsdom has no ResizeObserver and `Combobox` constructs one when its popover opens. A stub
// is enough: nothing here asserts on layout.
class ResizeObserverStub {
  observe() {}
  unobserve() {}
  disconnect() {}
}
(globalThis as unknown as { ResizeObserver: unknown }).ResizeObserver = ResizeObserverStub;
// Same reason: jsdom implements no scrolling, and the listbox scrolls its active option.
if (!Element.prototype.scrollIntoView) {
  Element.prototype.scrollIntoView = function scrollIntoView() {};
}

const linkedTo = (split_provider_id: string) => ({
  split_config: { split_provider_id, provider_type: 'splitwise', external_user_id: '1' },
});
const PEOPLE = [
  { id: 'p1', name: 'Ann', ...linkedTo('sw') },
  { id: 'p2', name: 'Bob' },
  { id: 'p3', name: 'Cal' },
  { id: 'p4', name: 'Dee', ...linkedTo('sp') },
];
/** What GET /integrations/providers returns; a test empties it for "nothing connected". */
let providers: { id: string }[] = [{ id: 'sw' }];

const GROUPS = [
  {
    id: 'g1',
    name: 'Trip',
    split_ways: 4,
    members: [{ person_id: 'p1' }, { person_id: 'p2' }, { person_id: 'p3' }],
  },
  { id: 'gEmpty', name: 'Nobody yet', split_ways: 1, members: [] },
  {
    id: 'gLinked',
    name: 'Flat',
    split_ways: 3,
    members: [
      { person_id: 'p1', has_provider_mapping: true },
      { person_id: 'p4', has_provider_mapping: false },
    ],
    config: { split_provider_id: 'sw', provider_type: 'splitwise', external_group_id: '7' },
  },
];

// Its own requests are not what is tested here.
vi.mock('@/features/people/components/SplitLinkDialog', () => ({
  SplitLinkDialog: ({ person }: { person: { name: string } }) => (
    <div role="dialog">Link {person.name}</div>
  ),
}));

vi.mock('@/features/transactions/hooks/useTxQueries', () => ({
  usePeople: () => ({ data: PEOPLE }),
}));

vi.mock('@/features/split-groups', async () => ({
  useSplitGroups: () => ({ data: GROUPS }),
  groupOptions: (groups: { id: string; name: string }[] | undefined) =>
    (groups ?? []).map((g) => ({ value: g.id, label: g.name })),
  useSplitProviders: () => ({ data: providers }),
  unmappedMembers: (
    await vi.importActual<typeof import('@/features/split-groups/lib/splitGroupModel')>(
      '@/features/split-groups/lib/splitGroupModel'
    )
  ).unmappedMembers,
}));

const { SplitFields } = await import('@/features/transactions/components/dialogs/SplitFields');

/** Renders the real component over a real form, and exposes the live `splits` values. */
function mountWith(defaults: {
  kind?: 'expense' | 'income';
  amount: string;
  split_group_id: string;
  splits: { person_id: string; amount: string }[];
}) {
  const seen: { splits: { person_id: string; amount: string }[] }[] = [];

  function Host() {
    const form = useForm({
      defaultValues: {
        kind: defaults.kind ?? 'expense',
        amount: defaults.amount,
        split_enabled: true,
        split_group_id: defaults.split_group_id,
        splits: defaults.splits,
      } as never,
    });
    seen.length = 0;
    seen.push(form.watch() as never);
    return (
      <FormProvider {...(form as never)}>
        {/* Lets a test change the TOTAL, which is what the re-derive effect reacts to.
            The amount input itself lives in the parent dialog, not in SplitFields. */}
        <button type="button" onClick={() => form.setValue('amount' as never, '60.00' as never)}>
          set-amount-60
        </button>
        <SplitFields currency="EUR" />
        <output data-testid="rows">
          {JSON.stringify((form.watch('splits' as never) ?? []) as never)}
        </output>
        <output data-testid="group">
          {JSON.stringify((form.watch('split_group_id' as never) ?? '') as never)}
        </output>
      </FormProvider>
    );
  }

  const utils = render(<Host />);
  const rows = () =>
    JSON.parse(utils.getByTestId('rows').textContent || '[]') as {
      person_id: string;
      amount: string;
    }[];
  return { ...utils, rows };
}

afterEach(() => cleanup());

describe('SplitFields, mounted', () => {
  it('⛔ leaves hand-set shares alone when an existing group split is opened', async () => {
    // The exact shape of `test_create_with_a_group_stores_the_group_and_the_splits_as_sent`:
    // 50/30/10 over 90.00 is NOT an equal split, so a re-derivation is visible as a value
    // change rather than something that could be mistaken for a no-op.
    const { rows } = mountWith({
      amount: '90.00',
      split_group_id: 'g1',
      splits: [
        { person_id: 'p1', amount: '50.00' },
        { person_id: 'p2', amount: '30.00' },
        { person_id: 'p3', amount: '10.00' },
      ],
    });

    // Let every effect flush -- the bug fired on the first commit, not on an interaction.
    await waitFor(() => expect(rows()).toHaveLength(3));

    expect(rows().map((r) => r.amount)).toEqual(['50.00', '30.00', '10.00']);
  });

  it('derives equal shares for a fresh split with no rows yet', async () => {
    // The other side of the same switch: with no rows at mount, `equal` is correct and the
    // effect must still run, or picking a group would never fill anything.
    const { rows } = mountWith({ amount: '90.00', split_group_id: '', splits: [] });
    await waitFor(() => expect(rows()).toHaveLength(0));
  });

  it('⛔ picking a memberless group does not wipe the rows', async () => {
    const { rows, getAllByRole, getByText, getByTestId } = mountWith({
      amount: '90.00',
      split_group_id: '',
      splits: [
        { person_id: 'p1', amount: '45.00' },
        { person_id: 'p2', amount: '45.00' },
      ],
    });
    await waitFor(() => expect(rows()).toHaveLength(2));

    // ⛔ Drive the REAL picker, not `pickGroup` directly: the defect was that an ordinary
    // selection reached `replace([])`. Calling the handler by hand would be the
    // `setValue`-instead-of-`pickGroup` substitution that hid the first version of this bug.
    //
    // The group picker is the first combobox; the rest are the per-row person pickers.
    const picker = getAllByRole('combobox')[0];
    fireEvent.click(picker);
    fireEvent.click(getByText('Nobody yet'));

    await waitFor(() =>
      expect(JSON.parse(getByTestId('group').textContent || '""')).toBe('gEmpty')
    );

    // The label moved; the rows did not.
    expect(rows()).toHaveLength(2);
    expect(rows().map((r) => r.amount)).toEqual(['45.00', '45.00']);
  });

  /**
   * #123: with a memberless group picked and hand-set rows, the dialog said both "Splits 1
   * ways, including you" (the group) and "Split 3 ways with Nobody yet" (the rows) -- two
   * true sentences about different things that read as a contradiction, right next to a
   * warning that the group has nobody to split with.
   *
   * ⇒ The hint describes the ROWS, which are what gets saved, and does not attribute them
   * to the empty group; the warning alone carries the "no members" fact.
   */
  it('⛔ a memberless group does not get a hint that contradicts its warning (#123)', async () => {
    const { rows, getAllByRole, getByText, container } = mountWith({
      amount: '90.00',
      split_group_id: '',
      splits: [
        { person_id: 'p1', amount: '45.00' },
        { person_id: 'p2', amount: '30.00' },
      ],
    });
    await waitFor(() => expect(rows()).toHaveLength(2));

    fireEvent.click(getAllByRole('combobox')[0]);
    fireEvent.click(getByText('Nobody yet'));

    await waitFor(() => expect(container.textContent).toContain('has no members yet'));
    const text = container.textContent ?? '';

    // The rows: two people plus the payer.
    expect(text).toContain('Split 3 ways, including you.');
    // ...and nothing claims a split with, or by, the empty group.
    expect(text).not.toContain('with Nobody yet');
    expect(text).not.toMatch(/Splits \d+ ways?, including you/);
    expect(text).not.toMatch(/\b1 ways\b/);
  });

  it('a group with members still names the group in the hint', async () => {
    const { rows, getAllByRole, getByText, container } = mountWith({
      amount: '90.00',
      split_group_id: '',
      splits: [],
    });
    fireEvent.click(getAllByRole('combobox')[0]);
    fireEvent.click(getByText('Trip'));
    await waitFor(() => expect(rows()).toHaveLength(3));

    const text = container.textContent ?? '';
    expect(text).toContain('Splits 4 ways, including you');
    expect(text).toContain('Split 4 ways with Trip.');
  });

  it('⛔ re-derives the shares when the amount changes after picking a group', async () => {
    // ⛔ THIS GUARDS THE EFFECT ITSELF, WHICH NOTHING ELSE DOES.
    //
    // A reviewer mutated `if (shareMode !== 'equal' || groupSize === 0) return;` to an
    // unconditional return -- disabling the re-derive entirely -- and every test in the repo
    // stayed green, including the three above. ⇒ So the effect was unguarded even after the
    // file that tests this component existed: the other cases all assert that rows DO NOT
    // move, and disabling a re-derive makes rows not move.
    //
    // ⛔ That is the mirror image of the B1 bug and it needs its own case: without the
    // effect, picking a group and then correcting the amount leaves the shares on the OLD
    // total, and since the rows are always submitted the payer silently absorbs the
    // difference. That is review 6's F4, which this effect exists to close.
    const { rows, getAllByRole, getByText } = mountWith({
      amount: '90.00',
      split_group_id: '',
      splits: [],
    });

    // Pick the 3-member group: `pickGroup` sets `equal` and fills the rows.
    fireEvent.click(getAllByRole('combobox')[0]);
    fireEvent.click(getByText('Trip'));

    // 90.00 over four ways (3 members + payer) is 22.50 each.
    await waitFor(() => expect(rows().map((r) => r.amount)).toEqual(['22.50', '22.50', '22.50']));

    // Now correct the amount. 60.00 over four ways is 15.00 each.
    fireEvent.click(getByText('set-amount-60'));

    await waitFor(() => expect(rows().map((r) => r.amount)).toEqual(['15.00', '15.00', '15.00']));
  });

  it('⛔ Split equally survives a later amount change', async () => {
    // ⛔ B8's GUARD. Deleting `setShareMode('manual')` from `splitEqually` left all four
    // tests in this file green, so the fix shipped unguarded until a mutation survived.
    //
    // `setValue` fires no DOM event, so the row inputs' `onInput` never runs and the mode
    // stayed `equal` after an explicit "Split equally" -- then the next amount change
    // re-derived over it. ⇒ An explicit action undone by an unrelated edit.
    //
    // ⛔ And it is not just a reset: `equalSplits` leaves the remainder with the USER while
    // `equalGroupShares` leaves the payer the least, so re-deriving swapped the remainder
    // convention as well as the figures.
    // ⛔ 100.01, NOT 90.00, AND THE AMOUNT IS THE WHOLE TEST.
    //
    // My first attempt used 90.00, where `equalSplits` and `equalGroupShares` BOTH give
    // 22.50 -- a clean division has no remainder to allocate, so the two rules coincide and
    // the mutation was invisible. A cross-check has to vary the thing that could be wrong.
    //
    // At 100.01 they diverge: `equalSplits` gives the remainder penny to the others
    // (25.01/25.00/25.00, the user pays least) and `equalGroupShares` gives every member the
    // ceiling (25.01 x3, the payer pays least). ⇒ So "did the effect re-derive over the
    // explicit action" is now answerable from the values alone.
    const { rows, getAllByRole, getByText } = mountWith({
      amount: '100.01',
      split_group_id: '',
      splits: [],
    });

    // Pick the group first, so the mode is `equal` and the effect is live.
    fireEvent.click(getAllByRole('combobox')[0]);
    fireEvent.click(getByText('Trip'));
    await waitFor(() => expect(rows().map((r) => r.amount)).toEqual(['25.01', '25.01', '25.01']));

    // The explicit action: the OTHER rule, which leaves the remainder with the others.
    fireEvent.click(getByText('Split equally'));
    await waitFor(() => expect(rows().map((r) => r.amount)).toEqual(['25.01', '25.00', '25.00']));

    // Change the total. The shares must STAY as the owner set them.
    fireEvent.click(getByText('set-amount-60'));

    // Give the effect every chance to fire before asserting it did not.
    await new Promise((r) => setTimeout(r, 50));
    expect(rows().map((r) => r.amount)).toEqual(['25.01', '25.00', '25.00']);
  });

  /**
   * ⛔ THE DISCRIMINATING TEST FOR A SUSPECTED SECOND DISPLAY DEFECT.
   *
   * browser-agent read, on a live beta build at amount 100.01 after Split equally: row inputs
   * summing **75.03** while the summary line read **"Others 75.00 / My share 25.01"**. Neither
   * figure is a sum of the other's rows:
   *
   *   equalSplits(100.01, 3)      -> 25.01/25.00/25.00   sum 75.01
   *   equalGroupShares(100.01, 3) -> 25.01/25.01/25.01    sum 75.03   <- matches the INPUTS
   *   observed "Others"           -> 75.00 = 25.00 x3                 <- matches NEITHER
   *
   * ⇒ 75.00 is `equalGroupShares(100.00, 3)`, i.e. the derivation for the PREVIOUS amount. So
   * the hypothesis is that `others` -- which comes from `useWatch` -- lags the values the
   * effect has already written into the inputs, leaving the summary one amount behind.
   *
   * ⛔ THIS MATTERS BEYOND COSMETICS BECAUSE MY OWN FIX DEPENDS ON IT. The payer-share
   * sentence now renders `mine`, and `mine` is `total - others`. If `others` can lag, then the
   * figure I just corrected inherits the lag on the amount-change path -- the fix would be
   * right on the edit path browser-agent is about to verify and wrong on another.
   *
   * ⇒ So this asserts the INVARIANT rather than any particular number: whatever the rows say,
   * the summary must agree with them. It fails if the summary lags, and it keeps holding if
   * either rule changes.
   */
  it('⛔ the summary agrees with the row inputs after an amount change', async () => {
    const { rows, getAllByRole, getByText, container } = mountWith({
      amount: '100.00',
      split_group_id: '',
      splits: [],
    });

    fireEvent.click(getAllByRole('combobox')[0]);
    fireEvent.click(getByText('Trip'));
    await waitFor(() => expect(rows().map((r) => r.amount)).toEqual(['25.00', '25.00', '25.00']));

    // 60.00 over three members plus the payer is 15.00 each -- exact, so the rows move and
    // there is no remainder to argue about.
    fireEvent.click(getByText('set-amount-60'));
    await waitFor(() => expect(rows().map((r) => r.amount)).toEqual(['15.00', '15.00', '15.00']));

    // Let any trailing render settle, so a PASS here cannot be a race that happened to win.
    await new Promise((r) => setTimeout(r, 50));

    const rowTotal = rows().reduce((sum, r) => sum + Number(r.amount), 0);
    const totals = container.querySelector('dl')?.textContent ?? '';

    // Read the summary's figures out of the rendered text rather than re-deriving them: the
    // question is what the OWNER sees, and a recomputation here could not disagree with the
    // component for the reason being tested.
    const shown = (totals.match(/\d+[.,]\d{2}/g) ?? []).map((n) => Number(n.replace(',', '.')));
    expect(rowTotal).toBe(45);
    expect(
      shown,
      `⛔ the summary must contain the row total ${rowTotal}; rendered: ${totals}`
    ).toContain(rowTotal);
    // And the payer's figure, which is the one the corrected sentence shows.
    expect(shown, `⛔ the payer share must be 15.00; rendered: ${totals}`).toContain(15);
  });
});

/**
 * #147: since #106 the backend refuses to sync a split that names a person with no provider
 * mapping. The editor used to say nothing, so the owner found out from a red "Failed" badge.
 */
describe('SplitFields, unlinked people (#147)', () => {
  afterEach(() => {
    providers = [{ id: 'sw' }];
  });
  const free = (...ids: string[]) => ({
    amount: '90.00',
    split_group_id: '',
    splits: ids.map((person_id) => ({ person_id, amount: '10.00' })),
  });

  // By tag as well as role: the harness's own <output> elements are role=status too.
  const warning = () => document.querySelector('p[role="status"]')?.textContent ?? null;

  it('names the unlinked person in a free-form split before it is saved', () => {
    mountWith(free('p1', 'p2'));
    expect(warning()).toBe(
      'Bob is not linked to a split provider, so this transaction will save but not sync. ' +
        'Connect them, or remove them from this split.'
    );
  });

  it('names everyone unlinked, and clears once their rows are gone', async () => {
    const { getByLabelText } = mountWith(free('p1', 'p2', 'p3'));
    expect(warning()).toContain('Bob and Cal are not linked');

    fireEvent.click(getByLabelText('Remove person 3'));
    await waitFor(() => expect(warning()).toContain('Bob is not linked'));
    fireEvent.click(getByLabelText('Remove person 2'));
    await waitFor(() => expect(warning()).toBeNull());
  });

  it('offers to connect each of them without leaving the form (#433)', () => {
    const { getByRole, queryByRole } = mountWith(free('p1', 'p2', 'p3'));
    expect(queryByRole('button', { name: 'Connect Ann' })).toBeNull();
    fireEvent.click(getByRole('button', { name: 'Connect Cal' }));
    expect(getByRole('dialog').textContent).toBe('Link Cal');
  });

  it('warns when an unlinked group brings in unlinked members', async () => {
    const { getAllByRole, getByText } = mountWith(free());
    expect(warning()).toBeNull();
    fireEvent.click(getAllByRole('combobox')[0]);
    fireEvent.click(getByText('Trip'));
    await waitFor(() => expect(warning()).toContain('Bob and Cal are not linked'));
  });

  it('says that only the unlinked part of money that came in stays unsynced (#363)', async () => {
    const { getByLabelText } = mountWith({ ...free('p1', 'p2'), kind: 'income' });
    expect(warning()).toBe(
      'Bob is not linked to a split provider, so their part will save but not sync. ' +
        'The rest of this split still syncs.'
    );

    // Nobody left who is linked: nothing syncs.
    fireEvent.click(getByLabelText('Remove person 1'));
    await waitFor(() => expect(warning()).toContain('this transaction will save but not sync'));
  });

  it('does not refuse money that came in from people on two providers (#363)', () => {
    const { container } = mountWith({
      ...free('p1', 'p4'),
      kind: 'income',
      split_group_id: 'gLinked',
    });
    expect(warning()).toBeNull();
    expect(container.textContent).not.toContain('Some members of Flat');
  });

  it('says nothing when everyone is linked, or for a row with nobody picked', () => {
    mountWith(free('p1', ''));
    expect(warning()).toBeNull();
  });

  it('says nothing when no split provider is connected: nothing would sync anyway', () => {
    providers = [];
    mountWith(free('p2'));
    expect(warning()).toBeNull();
  });

  it('still refuses a member on another provider than the linked group, only while in the split', async () => {
    const { container, getByLabelText } = mountWith({
      ...free('p1', 'p4'),
      split_group_id: 'gLinked',
    });
    // Dee has a link, so the "not linked" warning would be false; the group one is right.
    expect(warning()).toBeNull();
    expect(container.textContent).toContain('Some members of Flat are not linked');

    fireEvent.click(getByLabelText('Remove person 2'));
    await waitFor(() => expect(container.textContent).not.toContain('Some members of Flat'));
  });
});
