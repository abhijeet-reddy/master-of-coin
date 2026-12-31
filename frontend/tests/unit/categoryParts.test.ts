/** One transaction divided between several categories (#348). */
import { describe, expect, it } from 'vitest';
import type { Transaction } from '@/api/types';
import { spendOf as budgetSpend } from '@/features/budgets/lib/budgetsModel';
import { spendByCategory } from '@/features/categories/lib/categoriesModel';
import {
  leftToAssign,
  restForLast,
  type PartValues,
} from '@/features/transactions/forms/partsForm';
import {
  planSubmit,
  txFormDefaults,
  txFormSchema,
  TxFormMode,
  type TxFormValues,
} from '@/features/transactions/forms/transactionForm';
import { accountFlows } from '@/features/transactions/lib/ledger';
import { byPart, categoryText, countedAmount } from '@/features/transactions/lib/parts';

const part = (category_id: string, amount: string, more: Partial<PartValues> = {}): PartValues => ({
  category_id,
  amount,
  note: '',
  uncategorised: false,
  ...more,
});
const form = (p: Partial<TxFormValues> = {}): TxFormValues => ({
  ...txFormDefaults({ mode: TxFormMode.Create, baseCurrency: 'EUR', defaultAccountId: 'acc' }),
  title: 'Supermarket',
  amount: '50',
  category_id: 'old',
  parts_enabled: true,
  parts: [part('food', '35'), part('care', '15', { note: ' Shampoo ' })],
  ...p,
});
const divided = {
  id: 't1',
  user_id: 'u',
  account_id: 'acc',
  title: 'Supermarket',
  amount: '-50.00',
  category_id: 'food',
  date: '2026-09-24T14:30:00Z',
  parts: [
    { id: 'a', category_id: 'food', amount: '-35.00', note: null, user_share: '21.00' },
    { id: 'b', category_id: 'care', amount: '-15.00', note: 'Shampoo', user_share: '9.00' },
  ],
  created_at: '',
  updated_at: '',
} as Transaction;

const issues = (v: TxFormValues) => {
  const r = txFormSchema.safeParse(v);
  return r.success ? [] : r.error.issues.map((i) => `${i.path.join('.')}: ${i.message}`);
};

describe('the parts of the form', () => {
  it('accepts parts that add up, in exact cents', () => {
    expect(issues(form())).toEqual([]);
    const thirds = [part('a', '0.1'), part('b', '0.2')];
    expect(issues(form({ amount: '0.3', parts: thirds }))).toEqual([]);
  });

  it.each([
    [
      [part('a', '35'), part('b', '14.99')],
      'parts: The parts add up to 49.99, but the amount is 50.00',
    ],
    [
      [part('a', '35'), part('b', '15.01')],
      'parts: The parts add up to 50.01, but the amount is 50.00',
    ],
    [[part('a', '50')], 'parts: Add at least two parts, or turn this off'],
    [[part('a', '50'), part('b', '')], 'parts.1.amount: Enter an amount above 0'],
    [[part('a', '60'), part('b', '-10')], 'parts.1.amount: Enter an amount above 0'],
    [
      [part('a', '35.001'), part('b', '14.999')],
      'parts.0.amount: Amounts go to two decimal places',
    ],
    [[part('a', '35'), part('', '15')], 'parts.1.category_id: Pick a category'],
    [
      [part('a', '35'), part('b', '15', { note: 'x'.repeat(256) })],
      'parts.1.note: Keep the note under 256 characters',
    ],
  ])('refuses parts that do not divide the amount (%#)', (parts, message) => {
    expect(issues(form({ parts }))).toContain(message);
  });

  it('ignores half-typed parts once they are turned off', () => {
    expect(issues(form({ parts_enabled: false, parts: [part('', 'x')] }))).toEqual([]);
  });

  it('says what is left and puts it in the last part', () => {
    const parts = [part('a', '35.10'), part('b', '')];
    expect(leftToAssign(50, parts)).toBe(14.9);
    expect(restForLast(50, parts)).toBe('14.90');
    // It replaces what the last part has.
    expect(restForLast(50, [part('a', '35.10'), part('b', '20')])).toBe('14.90');
    expect(leftToAssign(50, [part('a', '60')])).toBe(-10);
    // Nothing to do, or nothing left for it.
    expect(restForLast(50, [part('a', '35'), part('b', '15')])).toBeNull();
    expect(restForLast(50, [part('a', '60'), part('b', '1')])).toBeNull();
    expect(restForLast(50, [])).toBeNull();
  });
});

describe('saving parts', () => {
  const edit = (v: Partial<TxFormValues> = {}) => {
    const src = { mode: TxFormMode.Edit, tx: divided, baseCurrency: 'EUR' };
    return planSubmit({ ...txFormDefaults(src), ...v }, divided);
  };
  const sent = [
    { category_id: 'food', amount: -35 },
    { category_id: 'care', amount: -15, note: 'Shampoo' },
  ];

  it('sends them signed like the transaction, without a category for the whole', () => {
    const body = planSubmit(form()).body;
    expect(body).toMatchObject({ amount: -50, parts: sent });
    expect(body).not.toHaveProperty('category_id');
    const income = planSubmit(form({ kind: 'income' })).body;
    expect(income).toMatchObject({ amount: 50, parts: [{ amount: 35 }, { amount: 15 }] });
  });

  it('opens and saves a divided transaction unchanged', () => {
    const body = edit().body;
    expect(body).toMatchObject({ parts: sent });
    expect(body).not.toHaveProperty('category_id');
  });

  it('removes them when turned off, and says nothing about them when there were none', () => {
    expect(edit({ parts_enabled: false }).body).toMatchObject({ parts: [], category_id: 'food' });
    expect(planSubmit(form({ parts_enabled: false })).body).not.toHaveProperty('parts');
  });

  it('keeps a part whose category was deleted', () => {
    const tx = {
      ...divided,
      parts: [{ ...divided.parts![0], category_id: null }, divided.parts![1]],
    };
    const v = txFormDefaults({ mode: TxFormMode.Edit, tx, baseCurrency: 'EUR' });
    expect(issues(v)).toEqual([]);
    expect(planSubmit(v, tx).body).toMatchObject({ parts: [{ category_id: null }, {}] });
  });

  it('copies them to a duplicate', () => {
    const v = txFormDefaults({ mode: TxFormMode.Duplicate, tx: divided, baseCurrency: 'EUR' });
    expect(planSubmit(v).body).toMatchObject({ parts: sent });
  });
});

describe('counting parts', () => {
  const categories = new Map(
    ['Food', 'Care', 'Home'].map((name) => [name.toLowerCase(), { name, color: '#123456' }])
  );
  const matched = { ...divided, matched: { amount: '-15.00', user_share: '9.00' } };

  it('names up to two categories', () => {
    expect(categoryText(divided, categories)).toBe('Food + Care');
    const third = { ...divided.parts![0], id: 'c', category_id: 'home' };
    expect(categoryText({ parts: [...divided.parts!, third] }, categories)).toBe('Food + 2 more');
    const none = { ...third, category_id: null };
    expect(categoryText({ parts: [divided.parts![0], none] }, categories)).toBe(
      'Food + Uncategorised'
    );
    expect(categoryText({ category_id: 'care' }, categories)).toBe('Care');
    expect(categoryText({}, categories)).toBeNull();
  });

  it('adds only the matching part to the totals of a filtered list', () => {
    expect(countedAmount(matched)).toBe('-15.00');
    expect(accountFlows([matched, { amount: '-10.00' }])).toMatchObject({ out: -25 });
    expect(budgetSpend(matched)).toBe(9);
    expect(budgetSpend({ ...matched, matched: undefined })).toBe(50);
  });

  it('counts each part once under its own category', () => {
    const ctx = { accounts: new Map(), base: 'EUR', rates: undefined } as unknown as Parameters<
      typeof spendByCategory
    >[1];
    const whole = { ...divided, parts: [], amount: '-10.00' };
    expect([...spendByCategory([divided, whole], ctx)]).toEqual([
      ['food', 45],
      ['care', 15],
    ]);
    expect(byPart(whole)).toEqual([whole]);
  });
});
