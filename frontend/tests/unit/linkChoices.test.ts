/** What the form looks for, what it asks, and what it sends (#365). */
import { describe, expect, it } from 'vitest';
import type { MatchPerson, Person, ProviderMatches, Transaction } from '@/api/types';
import { SplitProviderType } from '@/api/types';
import { TxFormMode, txFormDefaults, type TxFormValues } from '@/features/transactions/forms/transactionForm';
import {
  choicesTitle,
  isOpen,
  keptLocal,
  linkInputs,
  linkParts,
  LinkState,
  matchKey,
  matchRowOf,
  reasonText,
  saveSummary,
  whoLine,
  type LinkPicks,
} from '@/features/transactions/lib/linkChoices';

const SW = SplitProviderType.SPLITWISE;
const SP = SplitProviderType.SPLITPRO;
const person = (id: string, name: string, provider?: SplitProviderType) =>
  ({
    id,
    name,
    split_config: provider && { provider_type: provider, split_provider_id: 'x', external_user_id: id },
  }) as Person;
const PEOPLE = [person('arya', 'Arya', SW), person('jon', 'Jon', SW), person('sam', 'Sam', SP), person('bran', 'Bran')];

const form = (over: Partial<TxFormValues> = {}): TxFormValues => ({
  ...txFormDefaults({ mode: TxFormMode.Create, baseCurrency: 'EUR' }),
  title: 'Paid back',
  amount: '50',
  kind: 'income',
  account_id: 'current',
  date: '2026-12-24',
  time: '12:00',
  split_enabled: true,
  splits: [{ person_id: 'arya', amount: '50' }],
  ...over,
});

const answer = (over: Partial<ProviderMatches> = {}): ProviderMatches => ({
  provider_type: SW,
  status: 'checked',
  seen: 's1',
  preselected: { action: 'create' },
  suggestions: [],
  not_compared: 0,
  ...over,
});
const near = {
  expense_id: 'e1',
  title: 'Settle up',
  date: '2026-12-23T00:00:00Z',
  cost: '49.97',
  currency: 'EUR',
  exact: false,
  reasons: [{ kind: 'amount' as const, difference: '-0.03' }],
  people: [],
};

const parts = (found: ProviderMatches[] | undefined, over: Partial<Parameters<typeof linkParts>[0]> = {}) =>
  linkParts({
    row: matchRowOf(form())!,
    people: PEOPLE,
    found,
    failed: false,
    picks: {},
    kept: new Set(),
    ...over,
  });

describe('matchRowOf', () => {
  it('looks for what a save would send', () => {
    expect(matchRowOf(form())).toMatchObject({
      amount: 50,
      account_id: 'current',
      splits: [{ person_id: 'arya', amount: 50 }],
    });
    expect(matchRowOf(form({ kind: 'expense', amount: '80' }))?.amount).toBe(-80);
  });

  it('waits until the split can be saved', () => {
    for (const unfinished of [
      { amount: '' },
      { split_enabled: false },
      { account_id: '' },
      { splits: [] },
      { splits: [{ person_id: '', amount: '5' }] },
      { splits: [{ person_id: 'arya', amount: '' }] },
      { splits: [{ person_id: 'arya', amount: '51' }] },
      { date: '' },
    ])
      expect(matchRowOf(form(unfinished))).toBeNull();
    // A title is not needed to look.
    expect(matchRowOf(form({ title: '' }))).not.toBeNull();
  });

  it('names who paid when it was somebody else', () => {
    const row = matchRowOf(
      form({ payer: 'other', kind: 'expense', payer_person_id: 'arya', payer_currency: 'GBP' })
    );
    expect(row).toMatchObject({
      amount: -50,
      paid_by_other: { payer_person_id: 'arya', currency: 'GBP' },
    });
    expect(row?.splits).toBeUndefined();
  });

  it('does not look again because of the title', () => {
    const key = (v: TxFormValues) => matchKey(matchRowOf(v)!);
    expect(key(form({ title: 'Other' }))).toBe(key(form()));
    expect(key(form({ amount: '60' }))).not.toBe(key(form()));
  });
});

describe('linkParts', () => {
  it('has one question for each provider with somebody on it', () => {
    const row = matchRowOf(
      form({
        splits: [
          { person_id: 'arya', amount: '10' },
          { person_id: 'jon', amount: '10' },
          { person_id: 'sam', amount: '10' },
          { person_id: 'bran', amount: '10' },
        ],
      })
    )!;
    const all = parts(undefined, { row });
    expect(all.map((p) => [p.provider, p.who, p.state])).toEqual([
      [SW, 'Arya and Jon', LinkState.Checking],
      [SP, 'Sam', LinkState.Checking],
    ]);
  });

  it('asks nothing where the split is linked or can not be sent', () => {
    expect(parts([answer({ status: 'linked' })])).toEqual([]);
    expect(parts([answer({ status: 'blocked' })])).toEqual([]);
  });

  it('never reads a failure as "nothing there"', () => {
    for (const down of [
      parts([answer({ status: 'unreachable', preselected: null, seen: undefined })]),
      parts(undefined, { failed: true }),
    ]) {
      expect(down[0].state).toBe(LinkState.Down);
      expect(isOpen(down[0])).toBe(false);
      expect(linkInputs(down)).toEqual([
        { provider_type: SW, action: 'review', seen: 'unreachable' },
      ]);
    }
  });

  it('drops a pick once the answer it was made from is replaced', () => {
    const found = [answer({ preselected: null, suggestions: [near] })];
    const picks: LinkPicks = { [SW]: { seen: 's1', choice: { action: 'link', expense_id: 'e1' } } };
    expect(linkInputs(parts(found, { picks }))).toEqual([
      { provider_type: SW, action: 'link', expense_id: 'e1', seen: 's1' },
    ]);
    const later = parts([{ ...found[0], seen: 's2' }], { picks });
    expect(isOpen(later[0])).toBe(true);
  });

  it('keeps a split off the provider when it was kept off before', () => {
    const tx = { splits: [{ person_id: 'arya', sync_skipped: true }] } as Transaction;
    const kept = keptLocal(tx, PEOPLE);
    expect(parts([answer()], { kept })[0].value).toEqual({ action: 'local' });
    expect(keptLocal(undefined, PEOPLE).size).toBe(0);
  });
});

describe('words', () => {
  const money = (n: number) => `€${n.toFixed(2)}`;

  it('says beside Save what will happen', () => {
    const link = { action: 'link' as const, expense_id: 'e1' };
    const found = answer({ preselected: link, suggestions: [near] });
    expect(saveSummary([])).toBe('');
    expect(saveSummary(parts(undefined))).toBe('Looking for a match');
    expect(saveSummary(parts([answer()]))).toBe('Adds a new entry on Splitwise');
    expect(saveSummary(parts([found]))).toBe('Links to Settle up on Splitwise');
    expect(saveSummary(parts([{ ...found, preselected: null }]))).toBe(
      'Pick what to do on Splitwise'
    );
    expect(saveSummary(parts(undefined, { failed: true }))).toBe('Not sent to Splitwise yet');
  });

  it('names what was found', () => {
    expect(choicesTitle(answer())).toBe('Nothing like it on Splitwise');
    expect(choicesTitle(answer({ not_compared: 1 }))).toBe('No match found on Splitwise');
    expect(choicesTitle(answer({ suggestions: [near] }))).toBe('Possible match on Splitwise');
    const exact = { ...near, exact: true };
    expect(choicesTitle(answer({ suggestions: [exact, exact] }))).toBe(
      '2 on Splitwise match exactly'
    );
  });

  it('says how an expense differs', () => {
    const text = (r: Parameters<typeof reasonText>[0]) => reasonText(r, 'GBP', money);
    expect(text({ kind: 'amount', difference: '-0.03' })).toBe('€0.03 less');
    expect(text({ kind: 'amount', difference: '2.00' })).toBe('€2.00 more');
    expect(text({ kind: 'date', days: -1 })).toBe('1 day earlier');
    expect(text({ kind: 'date', days: 3 })).toBe('3 days later');
    expect(text({ kind: 'currency', converted: '50.00' })).toBe('In GBP, about €50.00');
  });

  it('says who paid', () => {
    const p = (name: string, paid: string, owed: string): MatchPerson => ({
      name,
      paid,
      owed,
      is_you: name === 'You',
    });
    expect(whoLine([p('You', '0.00', '50.00'), p('Arya', '50.00', '0.00')], money)).toBe(
      'Arya paid you'
    );
    expect(
      whoLine([p('You', '30.00', '10.00'), p('Arya', '0.00', '10.00'), p('Jon', '0.00', '10.00')], money)
    ).toBe('You paid, Arya owes €10.00 and Jon owes €10.00');
    expect(whoLine([p('You', '0.00', '20.00'), p('Arya', '50.00', '30.00')], money)).toBe(
      'Arya paid, you owe €20.00'
    );
    expect(whoLine([p('You', '20.00', '25.00'), p('Arya', '30.00', '25.00')], money)).toBe(
      'You and Arya paid'
    );
  });
});
