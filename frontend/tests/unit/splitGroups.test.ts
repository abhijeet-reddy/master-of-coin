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
  providerGroupOptions,
  unmappedMembers,
  wouldBlockSync,
} from '@/features/split-groups/lib/splitGroupModel';
import { planSubmit, txFormDefaults, TxFormMode } from '@/features/transactions/forms/transactionForm';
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

describe('splitGroupForm', () => {
  it('requires a name', () => {
    expect(splitGroupSchema.safeParse({ name: '', person_ids: [] }).success).toBe(false);
    expect(splitGroupSchema.safeParse({ name: 'Trip', person_ids: [] }).success).toBe(true);
  });

  it('reads defaults from an existing group without listing the owner', () => {
    const d = splitGroupDefaults(group());
    expect(d.name).toBe('Thai Massaaaaa');
    expect(d.person_ids).toEqual(['p1', 'p2']);
  });

  it('omits an empty member list on create', () => {
    expect(buildSplitGroupCreate({ name: ' Trip ', person_ids: [] })).toEqual({ name: 'Trip' });
    expect(buildSplitGroupCreate({ name: 'Trip', person_ids: ['p1'] })).toEqual({
      name: 'Trip',
      person_ids: ['p1'],
    });
  });

  it('only sends a changed name on update', () => {
    const before = group();
    expect(buildSplitGroupUpdate({ name: 'Thai Massaaaaa', person_ids: ['p1', 'p2'] }, before)).toEqual(
      {}
    );
    expect(buildSplitGroupUpdate({ name: 'Renamed', person_ids: ['p1', 'p2'] }, before)).toEqual({
      name: 'Renamed',
    });
  });

  it('detects membership changes regardless of order', () => {
    const before = group();
    expect(membersChanged({ name: 'x', person_ids: ['p2', 'p1'] }, before)).toBe(false);
    expect(membersChanged({ name: 'x', person_ids: ['p1'] }, before)).toBe(true);
    expect(membersChanged({ name: 'x', person_ids: ['p1', 'p2', 'p3'] }, before)).toBe(true);
  });
});

describe('splitGroupModel', () => {
  it('reports unmapped members only once a provider group is linked', () => {
    const unlinkedGroup = group({
      members: [{ person_id: 'p1', person_name: 'Anaswara', has_provider_mapping: false }],
    });
    // No provider mapping on the group: nothing will be pushed, so nothing is blocked.
    expect(unmappedMembers(unlinkedGroup)).toEqual([]);
    expect(wouldBlockSync(unlinkedGroup)).toBe(false);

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
      { value: '1', label: 'Alps', hint: '1 members' },
      { value: '2', label: 'Zurich', hint: '0 members' },
    ]);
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
   * With a group set and no hand edits, `splits` is OMITTED so the server derives.
   * Sent only when the form reports the array dirty -- which must come from the form
   * library, not a hand-rolled flag: the previous hand-rolled version was null on the
   * edit path and silently resubmitted stale shares.
   */
  it('omits splits for a group split the user has not edited', () => {
    const plan = planSubmit({
      ...base,
      split_enabled: true,
      split_group_id: 'g1',
      splits: [{ person_id: 'p1', amount: '25.00' }],
    });
    expect('splits' in plan.body).toBe(false);
  });

  it('sends splits for a group split once the user has edited one', () => {
    const plan = planSubmit(
      {
        ...base,
        split_enabled: true,
        split_group_id: 'g1',
        splits: [{ person_id: 'p1', amount: '90.00' }],
      },
      undefined,
      { splits: [{ amount: true }] }
    );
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
