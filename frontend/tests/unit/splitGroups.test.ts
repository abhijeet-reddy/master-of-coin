import { describe, expect, it } from 'vitest';
import { SplitProviderType, type SplitGroup } from '@/api/types';
import {
  buildSplitGroupCreate,
  buildSplitGroupUpdate,
  membersChanged,
  splitGroupDefaults,
  splitGroupSchema,
} from '@/features/split-groups/forms/splitGroupForm';
import {
  groupOptions,
  memberSummary,
  membersLabel,
  providerGroupOptions,
  unmappedMembers,
  waysLabel,
  wouldBlockSync,
} from '@/features/split-groups/lib/splitGroupModel';
import {
  planSubmit,
  txFormDefaults,
  txFormSchema,
  TxFormMode,
} from '@/features/transactions/forms/transactionForm';
import { equalSplits } from '@/features/transactions/lib/ledger';

function group(overrides: Partial<SplitGroup> = {}): SplitGroup {
  return {
    id: 'g1',
    user_id: 'u1',
    name: 'Thai Massaaaaa',
    members: [
      { person_id: 'p1', person_name: 'Nikil', has_provider_mapping: true },
      { person_id: 'p2', person_name: 'Hemanth', has_provider_mapping: true },
    ],
    split_ways: 3,
    transaction_count: 0,
    created_at: '2026-12-01T00:00:00Z',
    updated_at: '2026-12-01T00:00:00Z',
    ...overrides,
  };
}

const rows = (...ids: string[]) => ids.map((person_id) => ({ person_id }));

describe('splitGroupForm', () => {
  it('requires a name', () => {
    expect(splitGroupSchema.safeParse({ name: '', members: [] }).success).toBe(false);
    expect(splitGroupSchema.safeParse({ name: 'Trip', members: [] }).success).toBe(true);
  });

  it('reads defaults from an existing group without listing the owner', () => {
    const d = splitGroupDefaults(group());
    expect(d.name).toBe('Thai Massaaaaa');
    expect(d.members).toEqual(rows('p1', 'p2'));
  });

  it('omits an empty member list on create', () => {
    expect(buildSplitGroupCreate({ name: ' Trip ', members: [] })).toEqual({ name: 'Trip' });
    expect(buildSplitGroupCreate({ name: 'Trip', members: rows('p1') })).toEqual({
      name: 'Trip',
      person_ids: ['p1'],
    });
  });

  it('only sends a changed name on update', () => {
    const before = group();
    expect(
      buildSplitGroupUpdate({ name: 'Thai Massaaaaa', members: rows('p1', 'p2') }, before)
    ).toEqual({});
    expect(buildSplitGroupUpdate({ name: 'Renamed', members: rows('p1', 'p2') }, before)).toEqual({
      name: 'Renamed',
    });
  });

  it('detects membership changes regardless of order', () => {
    const before = group();
    expect(membersChanged({ name: 'x', members: rows('p2', 'p1') }, before)).toBe(false);
    expect(membersChanged({ name: 'x', members: rows('p1') }, before)).toBe(true);
    expect(membersChanged({ name: 'x', members: rows('p1', 'p2', 'p3') }, before)).toBe(true);
  });
});

describe('splitGroupModel', () => {
  it('reports unmapped members whether or not the group is linked (#147)', () => {
    const unlinkedGroup = group({
      members: [
        { person_id: 'p1', person_name: 'Anaswara', has_provider_mapping: false },
        { person_id: 'p2', person_name: 'Nikil', has_provider_mapping: true },
      ],
    });
    // The group pushes ungrouped, but the backend still refuses the unmapped person (#106).
    expect(unmappedMembers(unlinkedGroup).map((m) => m.person_name)).toEqual(['Anaswara']);
    expect(wouldBlockSync(unlinkedGroup)).toBe(true);

    const allMapped = group({
      members: [{ person_id: 'p2', person_name: 'Nikil', has_provider_mapping: true }],
    });
    expect(wouldBlockSync(allMapped)).toBe(false);

    const linked = group({
      members: [{ person_id: 'p1', person_name: 'Anaswara', has_provider_mapping: false }],
      config: {
        split_provider_id: 'sp1',
        provider_type: SplitProviderType.SPLITWISE,
        external_group_id: '103140176',
      },
    });
    expect(unmappedMembers(linked).map((m) => m.person_name)).toEqual(['Anaswara']);
    expect(wouldBlockSync(linked)).toBe(true);
  });

  it('summarises membership with the owner always included', () => {
    expect(memberSummary(group({ members: [] }))).toBe('Just you');
    expect(
      memberSummary(
        group({ members: [{ person_id: 'p1', person_name: 'Nikil', has_provider_mapping: true }] })
      )
    ).toBe('You and Nikil');
    expect(memberSummary(group())).toBe('You, Nikil and Hemanth');
    expect(
      memberSummary(
        group({
          members: [
            { person_id: 'p1', person_name: 'Nikil', has_provider_mapping: true },
            { person_id: 'p2', person_name: 'Hemanth', has_provider_mapping: true },
            { person_id: 'p3', person_name: 'Aditya', has_provider_mapping: true },
            { person_id: 'p4', person_name: 'Mahendar', has_provider_mapping: true },
          ],
        })
      )
    ).toBe('You, Nikil, Hemanth and 2 more');
  });

  it('shows the split count including the owner in the picker hint', () => {
    expect(groupOptions([group()])).toEqual([
      { value: 'g1', label: 'Thai Massaaaaa', hint: '3 ways' },
    ]);
  });

  it('says "1 way", not "1 ways", for a memberless group in the picker (#123)', () => {
    expect(groupOptions([group({ members: [], split_ways: 1 })])).toEqual([
      { value: 'g1', label: 'Thai Massaaaaa', hint: '1 way' },
    ]);
  });

  it('sorts provider groups by name and counts members', () => {
    expect(
      providerGroupOptions([
        { external_group_id: '2', name: 'Zurich', members: [] },
        {
          external_group_id: '1',
          name: 'Alps',
          members: [{ external_user_id: 'x', full_name: 'X' }],
        },
      ])
    ).toEqual([
      { value: '1', label: 'Alps', hint: '1 member' },
      { value: '2', label: 'Zurich', hint: '0 members' },
    ]);
  });

  it('pluralises ways and members: "1 way", "1 member" (#129)', () => {
    expect([waysLabel(1), waysLabel(2), membersLabel(1), membersLabel(0), membersLabel(3)]).toEqual(
      ['1 way', '2 ways', '1 member', '0 members', '3 members']
    );
  });
});

describe('equalSplits survives the client-arithmetic removal', () => {
  /**
   * `equalGroupShares` was deleted: the server derives group shares and the UI only
   * displays them. `equalSplits` is deliberately NOT deleted -- it serves FREE-FORM
   * splitting, duplicates nothing (the server never derives free-form shares, it
   * stores what is sent), so it has no counterpart to drift from. 239 live
   * transactions use free-form splits.
   */
  it('still powers the free-form Split equally button', () => {
    expect(equalSplits(100.01, 4)).toEqual(['20.01', '20.00', '20.00', '20.00']);
    expect(equalSplits(17.43, 1)).toEqual(['8.72']);
  });
});

const baseForm = {
  title: 'Thai massage',
  amount: '100.00',
  kind: 'expense' as const,
  payer: 'self' as const,
  account_id: 'a1',
  payer_person_id: '',
  payer_currency: 'EUR',
  category_id: '',
  parts_enabled: false,
  parts: [],
  date: '2026-12-01',
  time: '12:00',
  notes: '',
  split_enabled: false,
  split_group_id: '',
  splits: [] as { person_id: string; amount: string }[],
  participants: [] as never[],
  payment: false,
  payment_person_id: '',
  payment_several: false,
  user_index: -1,
};

describe('txFormSchema: an amount too small to split', () => {
  // ⛔ B7's GUARD, WHICH SHIPPED UNGUARDED UNTIL A MUTATION SURVIVED.
  //
  // Deleting the refusal left all 300 frontend tests green. The earlier attempt at this
  // problem -- dropping zero-amount rows at submit -- was worse than no fix: on an EDIT it
  // sends `splits: []` for a transaction that HAS stored rows, so the backend deletes them
  // all and orphans the provider expense, with a 200. That is the state B3 was fixed to
  // prevent, reached by arithmetic instead of by a picker.
  //
  // ⇒ So the rule is refusal, and the invariant it protects is **a group label implies rows
  // exist**. Zero rows happen exactly when `cents < members`: 1 cent at 2 members up to 11
  // at 12, and `each` is a scalar so it is all rows or none.
  const small = {
    ...baseForm,
    amount: '0.02',
    split_enabled: true,
    split_group_id: 'g1',
    splits: [
      { person_id: 'p1', amount: '0.00' },
      { person_id: 'p2', amount: '0.00' },
      { person_id: 'p3', amount: '0.00' },
    ],
  };

  it('refuses 0.02 across three people', () => {
    const result = txFormSchema.safeParse(small);
    expect(result.success).toBe(false);
    if (!result.success) {
      const messages = result.error.issues.map((i) => i.message);
      expect(messages.some((m) => m.includes('cannot be split across 3 people'))).toBe(true);
    }
  });

  it('⛔ accepts a large two-decimal amount: 131072.02 was REFUSED by the first fix', () => {
    // ⛔ THE REGRESSION GUARD FOR A FIX THAT WAS ITSELF A MONEY BUG.
    //
    // `atMostCents` first used an ABSOLUTE 1e-9 tolerance on `Number(v) * 100`. Above ~1.3e5
    // one ulp of that product exceeds the tolerance, so ordinary 2dp amounts were refused:
    // `131072.02 * 100` is `13107201.999999998`. Measured 1,174,405 false rejections over
    // 0.01..200,000.00 -- and the original sweep that cleared it only went to 200.00.
    //
    // ⇒ So this test pins the FIRST failing value by name, not a round number near it. A
    // sweep that stops short is how the bug got in; a test on 100.00 would not have caught it.
    //
    // ⛔ AND IT IS A BAND, NOT A THRESHOLD - WHICH IS WHY A TUNED TOLERANCE IS NOT A FIX.
    // Measured over 0.01..200,000.00:
    //
    //        0 - 131,072.00    0.00% refused
    //  131,072 - 167,772      32.00% refused     <- the band
    //  167,772 - 200,000       0.00% refused
    //
    // The band starts at 2^17 and ends at 2^24 cents (167,772.16). ⇒ So three honest sweeps
    // produced 0%, 0% and 9.19% because each sampled a different side of a discontinuity, and
    // **a rate quoted across it describes no actual input**.
    //
    // ⛔ The consequence for whoever edits this next: a float tolerance re-tuned until
    // 131072.02 passes can still fail at 160000.xx, and the value a future author tests is
    // the one in this test. The string check has no scale and no tolerance, so there is
    // nothing to tune - keep it that way rather than making it "cleaner".
    const big = {
      ...baseForm,
      amount: '131072.02',
      split_enabled: true,
      splits: [{ person_id: 'p1', amount: '65536.01' }],
    };
    expect(txFormSchema.safeParse(big).success).toBe(true);
  });

  it('⛔ accepts a PADDED amount: 1.500 was refused by the second fix', () => {
    // ⛔ THE REGRESSION GUARD FOR THE REPAIR OF THE REPAIR.
    //
    // Fix 1 (float tolerance) refused 131072.02. Fix 2 counted CHARACTERS after the point and
    // refused `1.500` / `5.000` / `25.000` -- padding a spreadsheet or a bank export produces
    // for free -- telling the owner "Amounts go to two decimal places" about an input with ONE
    // decimal place. Fix 3 stripped trailing zeros and then refused `1e2` (= 100), `1.005e3`
    // (= 1005) and `0x10` (= 16).
    //
    // ⇒ Three attempts, three false-refusal sets, one cause: **the predicate was reading the
    // typed TEXT when the thing validated is `Number(v)`** -- that is what `planSubmit` sends
    // and what the server parses. So the check now parses first and asks whether the number
    // survives a two-decimal round trip.
    //
    // These are the values each attempt got wrong, pinned by name so the next author cannot
    // "simplify" back into any of them.
    for (const amount of ['1.500', '5.000', '25.000', '1.5000000', '0.100', '1e2', '1.005e3']) {
      const ok = { ...baseForm, amount, split_enabled: false, splits: [] };
      expect(txFormSchema.safeParse(ok).success, `${amount} must be accepted`).toBe(true);
    }
  });

  it('⛔ refuses exponent notation that IS finer than a cent, instead of failing open', () => {
    // Fix 2 returned `true` for anything the plain-decimal regex did not match, so `1.0005e1`
    // (= 10.005) sailed through the form and came back as a 422 from the server -- the exact
    // "discover on save that it was never storable" UX this refinement exists to prevent.
    for (const amount of ['1.0005e1', '1e-3', '1.5e-7']) {
      const bad = { ...baseForm, amount, split_enabled: false, splits: [] };
      expect(txFormSchema.safeParse(bad).success, `${amount} must be refused`).toBe(false);
    }
  });

  it('still refuses three decimals at every scale', () => {
    // The other direction, at both ends, so the string check cannot be relaxed into
    // accepting sub-cent input for large values.
    for (const amount of ['0.126', '33.334', '131072.025']) {
      const bad = { ...baseForm, amount, split_enabled: false, splits: [] };
      const result = txFormSchema.safeParse(bad);
      expect(result.success).toBe(false);
    }
  });

  it('accepts the same split one cent above the band', () => {
    // 3 cents across 3 members: each takes 0.01, the payer keeps 0.00. The boundary is
    // `cents < members`, so 3 is the first acceptable total here -- asserted so the guard
    // cannot be widened into refusing legitimate small splits.
    const ok = {
      ...small,
      amount: '0.03',
      splits: [
        { person_id: 'p1', amount: '0.01' },
        { person_id: 'p2', amount: '0.01' },
        { person_id: 'p3', amount: '0.01' },
      ],
    };
    expect(txFormSchema.safeParse(ok).success).toBe(true);
  });
});

describe('planSubmit with a split group', () => {
  const base = {
    title: 'Thai massage',
    amount: '100.00',
    kind: 'expense' as const,
    payer: 'self' as const,
    account_id: 'a1',
    payer_person_id: '',
    payer_currency: 'EUR',
    category_id: '',
    date: '2026-12-01',
    time: '12:00',
    notes: '',
    split_enabled: false,
    split_group_id: '',
    splits: [],
    participants: [],
    payment: false,
    payment_person_id: '',
    payment_several: false,
    user_index: -1,
  };

  it('omits the group on create when none is picked', () => {
    const plan = planSubmit(base);
    expect('split_group_id' in plan.body).toBe(false);
  });

  it('sends the group on create when one is picked', () => {
    const plan = planSubmit({ ...base, split_enabled: true, split_group_id: 'g1' });
    expect(plan.body).toMatchObject({ split_group_id: 'g1' });
  });

  /**
   * F5: hiding the split section left `split_group_id` in form state, so saving an
   * explicitly un-split transaction still sent a group. The server then derived a row
   * per member and pushed a Splitwise expense for a transaction the user had just
   * un-split.
   */
  it('does NOT send the group when splitting is turned off', () => {
    const plan = planSubmit({ ...base, split_enabled: false, split_group_id: 'g1' });
    expect('split_group_id' in plan.body).toBe(false);
  });

  it('clears the group on edit when splitting is turned off', () => {
    const editing = { id: 't1', account_id: 'a1' } as never;
    const plan = planSubmit({ ...base, split_enabled: false, split_group_id: 'g1' }, editing);
    expect(plan.body.split_group_id).toBeNull();
  });

  /**
   * ⛔ `splits` IS ALWAYS SENT. THERE IS NO GATE, SO THERE IS NOTHING TO INFER.
   *
   * Two tests used to live here and both encoded the gate the 2026-12-12 ruling deleted:
   *
   *  - "omits splits for a group split the user has not edited" asserted
   *    `'splits' in plan.body === false`. That was the server-derives path, which no longer
   *    exists -- so it failed, and it is the only frontend test that has been red.
   *
   *  - ⛔ "sends splits for a group split once the user has edited one" passed a THIRD
   *    argument, `{ splits: [{ amount: true }] }`, to a `planSubmit` that takes two. The
   *    extra argument was silently ignored and the assertion passed because splits are now
   *    always sent -- **a test passing for a reason unrelated to what it claimed to check.**
   *    It would have gone on passing if the dirty-map logic had been reinstated wrongly.
   *
   * ⇒ Replaced by the invariant that actually holds: splitting enabled means the rows go,
   * whatever anyone has or has not touched. Three attempts to infer "did the owner edit this"
   * produced two money bugs; the rule now has no input to get wrong.
   */
  it('always sends splits when splitting is enabled, edited or not', () => {
    const plan = planSubmit({
      ...base,
      split_enabled: true,
      split_group_id: 'g1',
      splits: [{ person_id: 'p1', amount: '25.00' }],
    });
    expect(plan.body.splits).toEqual([{ person_id: 'p1', amount: 25 }]);
  });

  it('sends the edited amounts verbatim, with no re-derivation', () => {
    // 90.00 against a 100.00 total is NOT an equal split, so this would differ from any
    // derived value -- which is what makes it evidence that nothing re-divided it.
    const plan = planSubmit({
      ...base,
      split_enabled: true,
      split_group_id: 'g1',
      splits: [{ person_id: 'p1', amount: '90.00' }],
    });
    expect(plan.body.splits).toEqual([{ person_id: 'p1', amount: 90 }]);
  });

  /**
   * The asymmetry that matters: on an EDIT, an empty picker has to send an explicit
   * null. The server reads an absent field as "leave it alone", so sending undefined
   * would make clearing a group silently impossible, exactly like `splits: []` has to
   * be sent explicitly to clear splits.
   */
  it('sends an explicit null on edit so the group can be cleared', () => {
    const editing = { id: 't1', account_id: 'a1' } as never;
    const plan = planSubmit({ ...base, split_group_id: '' }, editing);
    expect(plan.body.split_group_id).toBeNull();
  });

  it('sends the new group on edit when one is picked', () => {
    const editing = { id: 't1', account_id: 'a1' } as never;
    const plan = planSubmit({ ...base, split_enabled: true, split_group_id: 'g2' }, editing);
    expect(plan.body.split_group_id).toBe('g2');
  });
});

describe('txFormDefaults', () => {
  it('reads the stored group back into the form', () => {
    const tx = {
      id: 't1',
      user_id: 'u1',
      account_id: 'a1',
      title: 'Thai massage',
      amount: '-100.00',
      date: '2026-12-01T12:00:00Z',
      created_at: '2026-12-01T12:00:00Z',
      updated_at: '2026-12-01T12:00:00Z',
      split_group_id: 'g1',
      splits: [{ id: 's1', person_id: 'p1', amount: '25.00', sync_skipped: false }],
    } as never;
    const d = txFormDefaults({ mode: TxFormMode.Edit, tx, baseCurrency: 'EUR' } as never);
    expect(d.split_group_id).toBe('g1');
  });

  it('leaves the group empty for a free-form split', () => {
    const tx = {
      id: 't1',
      user_id: 'u1',
      account_id: 'a1',
      title: 'Lunch',
      amount: '-20.00',
      date: '2026-12-01T12:00:00Z',
      created_at: '2026-12-01T12:00:00Z',
      updated_at: '2026-12-01T12:00:00Z',
      splits: [],
    } as never;
    const d = txFormDefaults({ mode: TxFormMode.Edit, tx, baseCurrency: 'EUR' } as never);
    expect(d.split_group_id).toBe('');
  });
});
