import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import type { Transaction } from '@/api/types';
import {
  planSubmit,
  txFormDefaults,
  txFormSchema,
  TxFormMode,
  type TxFormValues,
} from '@/features/transactions/forms/transactionForm';

const saved = process.env.TZ;
process.env.TZ = 'Asia/Kolkata';
beforeAll(() => {
  process.env.TZ = 'Asia/Kolkata';
});
afterAll(() => {
  process.env.TZ = saved;
});

const now = new Date(2026, 8, 27, 12, 0);
const base = (p: Partial<TxFormValues> = {}): TxFormValues => ({
  ...txFormDefaults({ mode: TxFormMode.Create, baseCurrency: 'EUR', defaultAccountId: 'acc' }, now),
  title: 'Lunch',
  amount: '30',
  date: '2026-09-25',
  time: '13:00',
  ...p,
});
const existing: Transaction = {
  id: 't1',
  user_id: 'u',
  account_id: 'acc',
  title: 'Dinner',
  amount: '-30.00',
  date: '2026-09-24T14:30:00Z',
  splits: [
    { id: 's', person_id: 'p1', person_name: 'Sam', amount: '10.00' },
  ] as Transaction['splits'],
  created_at: '',
  updated_at: '',
};

describe('txFormDefaults', () => {
  it('edit shows the stored instant in local time with splits', () => {
    const v = txFormDefaults({ mode: TxFormMode.Edit, tx: existing, baseCurrency: 'EUR' }, now);
    // 14:30 UTC is 20:00 in India.
    expect(v).toMatchObject({
      date: '2026-09-24',
      time: '20:00',
      amount: '30',
      kind: 'expense',
      split_enabled: true,
    });
    expect(v.splits).toEqual([{ person_id: 'p1', amount: '10' }]);
  });
  it('duplicate copies the what, not the when or the splits', () => {
    const v = txFormDefaults(
      { mode: TxFormMode.Duplicate, tx: existing, baseCurrency: 'EUR' },
      now
    );
    expect(v).toMatchObject({
      title: 'Dinner',
      date: '2026-09-27',
      time: '12:00',
      split_enabled: false,
      splits: [],
    });
  });
  it('keeps the currency of an expense someone else paid (#350)', () => {
    const debt_metadata = {
      payer_person_id: 'p1',
      payer_person_name: 'Robin',
      currency: 'INR',
      total_cost: '30.00',
    };
    for (const mode of [TxFormMode.Edit, TxFormMode.Duplicate]) {
      const tx = { ...existing, debt_metadata };
      expect(txFormDefaults({ mode, tx, baseCurrency: 'EUR' }, now).payer_currency).toBe('INR');
      expect(txFormDefaults({ mode, tx: existing, baseCurrency: 'EUR' }, now).payer_currency).toBe(
        'EUR'
      );
    }
  });
  it('duplicate keeps the account only when the picker offers it (#254)', () => {
    const src = { mode: TxFormMode.Duplicate, tx: existing, baseCurrency: 'EUR' };
    expect(txFormDefaults(src, now).account_id).toBe('');
    expect(txFormDefaults({ ...src, copyAccountId: existing.account_id }, now).account_id).toBe(
      existing.account_id
    );
  });
});

describe('txFormSchema', () => {
  it('rejects a split whose shares exceed the amount', () => {
    const r = txFormSchema.safeParse(
      base({ split_enabled: true, splits: [{ person_id: 'p1', amount: '40' }] })
    );
    expect(r.success).toBe(false);
  });
  it('requires an account when you paid', () => {
    expect(txFormSchema.safeParse(base({ account_id: '' })).success).toBe(false);
  });
});

describe('planSubmit', () => {
  it('creates an expense with a negative amount and the local time as UTC', () => {
    const plan = planSubmit(base());
    expect(plan.kind).toBe('create');
    expect(plan.body).toMatchObject({
      title: 'Lunch',
      amount: -30,
      account_id: 'acc',
      date: '2026-09-25T07:30:00.000Z',
    });
    expect('splits' in plan.body).toBe(false);
  });
  it('an edit that turns splitting off clears the splits', () => {
    const v = txFormDefaults({ mode: TxFormMode.Edit, tx: existing, baseCurrency: 'EUR' }, now);
    const plan = planSubmit({ ...v, split_enabled: false }, existing);
    expect(plan).toMatchObject({ kind: 'update', id: 't1', body: { splits: [] } });
  });
  describe('emptied notes and category (#324)', () => {
    const noted: Transaction = { ...existing, notes: 'Table by the window', category_id: 'cat' };
    const edit = (tx: Transaction, p: Partial<TxFormValues>) =>
      planSubmit(
        { ...txFormDefaults({ mode: TxFormMode.Edit, tx, baseCurrency: 'EUR' }, now), ...p },
        tx
      ).body;

    it.each(['', '  \n'])('an edit sends emptied notes %j as an empty string', (notes) => {
      expect(edit(noted, { notes })).toMatchObject({ notes: '', category_id: 'cat' });
    });
    it('an edit sends a removed category as null', () => {
      expect(edit(noted, { category_id: '' })).toMatchObject({
        notes: 'Table by the window',
        category_id: null,
      });
    });
    it('an edit of a paid-by-others transaction sends both too', () => {
      const debt = {
        ...noted,
        splits: [],
        debt_metadata: { payer_person_id: 'p1', expense_participants: [] },
      } as unknown as Transaction;
      expect(edit(debt, { notes: '', category_id: '' })).toMatchObject({
        notes: '',
        category_id: null,
        account_id: 'acc',
      });
    });
    it('an edit says nothing about notes that were never there', () => {
      // An empty string would be pushed to the provider, over what a friend wrote there.
      expect(edit(existing, { title: 'Late dinner' }).notes).toBeUndefined();
    });
    it('a new transaction leaves both out', () => {
      const body = JSON.parse(JSON.stringify(planSubmit(base()).body));
      expect(body).not.toHaveProperty('notes');
      expect(body).not.toHaveProperty('category_id');
    });
  });
  it('someone else paying creates a debt transaction in their currency', () => {
    const plan = planSubmit(
      base({ payer: 'other', payer_person_id: 'p1', payer_currency: 'GBP', account_id: '' })
    );
    expect(plan).toMatchObject({
      kind: 'createDebt',
      body: { payer_person_id: 'p1', currency: 'GBP', amount: -30 },
    });
  });
  it('income keeps a positive amount', () => {
    expect(planSubmit(base({ kind: 'income' })).body.amount).toBe(30);
  });
});
