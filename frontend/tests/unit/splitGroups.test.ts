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
import { equalGroupShares, equalSplits } from '@/features/transactions/lib/ledger';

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

describe('equalGroupShares', () => {
  it('keeps members equal and leaves the payer the smallest share', () => {
    // 618.79 over five ways: members take the ceiling 123.76, payer keeps 123.75.
    const shares = equalGroupShares(618.79, 4);
    expect(shares).toEqual(['123.76', '123.76', '123.76', '123.76']);
    const payer = Math.round(618.79 * 100) - shares.reduce((a, b) => a + Math.round(Number(b) * 100), 0);
    expect(payer / 100).toBe(123.75);
  });

  it('matches the backend rather than equalSplits, which leaves members a penny apart', () => {
    // equalSplits hands the spare pennies out one at a time.
    expect(equalSplits(100.01, 4)).toEqual(['20.01', '20.00', '20.00', '20.00']);
    // equalGroupShares keeps the others identical.
    expect(equalGroupShares(100.01, 4)).toEqual(['20.01', '20.01', '20.01', '20.01']);
  });

  it('is exact when the division comes out even', () => {
    expect(equalGroupShares(100, 4)).toEqual(['20.00', '20.00', '20.00', '20.00']);
  });

  it('never charges the members more than the whole bill', () => {
    for (let people = 1; people <= 8; people++) {
      for (let cents = 0; cents <= 400; cents++) {
        const total = cents / 100;
        const shares = equalGroupShares(total, people);
        const membersTotal = shares.reduce((a, b) => a + Math.round(Number(b) * 100), 0);
        expect(membersTotal).toBeLessThanOrEqual(cents);
      }
    }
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
    const plan = planSubmit({ ...base, split_group_id: 'g1' });
    expect(plan.body).toMatchObject({ split_group_id: 'g1' });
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
    const plan = planSubmit({ ...base, split_group_id: 'g2' }, editing);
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
