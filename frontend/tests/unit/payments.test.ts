/** Money between the user and other people (#364): the form's rules, what it sends, and how rows read. */
import { describe, expect, it } from 'vitest';
import type { Person, Transaction } from '@/api/types';
import {
  balanceAfter,
  balanceBefore,
  paymentShares,
  paymentTitle,
  personInTitle,
  toSettle,
} from '@/features/transactions/forms/paymentForm';
import {
  planMark,
  planSubmit,
  txFormDefaults,
  TxFormMode,
  txFormSchema,
  type TxFormValues,
} from '@/features/transactions/forms/transactionForm';
import {
  canChangeKind,
  ledgerRow,
  splitLines,
  type LedgerContext,
} from '@/features/transactions/lib/ledger';
import { matchRowOf } from '@/features/transactions/lib/linkChoices';
import { needsCategory } from '@/features/transactions/lib/parts';

const person = (id: string, name: string, net = '0', currency = 'EUR') =>
  ({
    id,
    name,
    debts: [{ currency, owes_me: '0', i_owe: '0', net }],
    transaction_count: 1,
  }) as Person;
const PEOPLE = [person('arya', 'Arya Stark', '60.00'), person('bran', 'Bran', '-25.50')];

const tx = (over: Partial<Transaction> = {}) =>
  ({
    id: 't1',
    account_id: 'current',
    title: 'Transfer from ARYA S',
    amount: '60.00',
    date: '2026-12-24T12:00:33Z',
    created_at: '',
    updated_at: '',
    ...over,
  }) as Transaction;
const split = (person_id: string, amount: string) =>
  ({ id: `s-${person_id}`, person_id, amount }) as NonNullable<Transaction['splits']>[number];

const form = (over: Partial<TxFormValues> = {}): TxFormValues => ({
  ...txFormDefaults({ mode: TxFormMode.Create, baseCurrency: 'EUR' }),
  title: 'Payment from Arya',
  amount: '60',
  kind: 'income',
  account_id: 'current',
  date: '2026-12-24',
  time: '12:00',
  payment: true,
  payment_person_id: 'arya',
  ...over,
});
const refusals = (v: TxFormValues) => {
  const result = txFormSchema.safeParse(v);
  return result.success ? [] : result.error.issues.map((i) => [i.path.join('.'), i.message]);
};
const several = (splits: TxFormValues['splits']) => form({ payment_several: true, splits });

describe('what a payment needs', () => {
  it('settles the balance of the sender with all of it, unless divided', () => {
    expect(paymentShares(form())).toEqual([{ person_id: 'arya', amount: '60' }]);
    const splits = [{ person_id: 'bran', amount: '60' }];
    expect(paymentShares(several(splits))).toEqual(splits);
    expect(refusals(form())).toEqual([]);
    expect(refusals(several(splits))).toEqual([]);
  });

  it('asks who, by direction', () => {
    expect(refusals(form({ payment_person_id: '' }))).toEqual([
      ['payment_person_id', 'Pick who sent it'],
    ]);
    expect(refusals(form({ payment_person_id: '', kind: 'expense' }))).toEqual([
      ['payment_person_id', 'Pick who received it'],
    ]);
  });

  it('asks for the person with the amount, and for a title only after that', () => {
    const empty = { title: '', amount: '', payment_person_id: '' };
    expect(refusals(form(empty)).map(([path]) => path)).toEqual(['amount', 'payment_person_id']);
    expect(refusals(form({ title: ' ' }))).toEqual([['title', 'Title is required']]);
    expect(refusals(form({ title: '', payment: false, payment_person_id: '' }))).toEqual([
      ['title', 'Title is required'],
    ]);
  });

  it('refuses amounts that are more or less than the payment, to the cent', () => {
    const wrong = [['splits', 'The amounts must add up to the whole payment']];
    const rows = (a: string, b: string) =>
      several([
        { person_id: 'arya', amount: a },
        { person_id: 'bran', amount: b },
      ]);
    expect(refusals(rows('20', '39.99'))).toEqual(wrong);
    expect(refusals(rows('20', '40.01'))).toEqual(wrong);
    expect(refusals(rows('19.9', '40.10'))).toEqual([]);
  });

  it('refuses one person twice', () => {
    const v = several([
      { person_id: 'arya', amount: '20' },
      { person_id: 'arya', amount: '40' },
    ]);
    expect(refusals(v)).toEqual([['splits.1.person_id', 'This person is already on the list']]);
  });
});

describe('balances before and after', () => {
  const [arya, bran] = PEOPLE;

  it('moves in the direction of the money', () => {
    expect(balanceAfter(6000, 'income', 6000)).toBe(0);
    expect(balanceAfter(6000, 'income', 7500)).toBe(-1500);
    expect(balanceAfter(-2550, 'expense', 2550)).toBe(0);
  });

  it('counts only the currency of the payment', () => {
    expect(balanceBefore(arya, 'EUR')).toBe(6000);
    expect(balanceBefore(arya, 'GBP')).toBe(0);
    expect(balanceBefore(undefined, 'EUR')).toBe(0);
  });

  it('leaves the edited transaction out, in the currency it was saved in', () => {
    const saved = { tx: tx({ splits: [split('arya', '-20.00')] }), currency: 'EUR' };
    expect(balanceBefore(arya, 'EUR', saved)).toBe(8000);
    expect(balanceBefore(bran, 'EUR', saved)).toBe(-2550);
    expect(balanceBefore(arya, 'GBP', saved)).toBe(0);
  });

  it('suggests only what this direction can settle', () => {
    expect(toSettle(6000, 'income')).toBe(6000);
    expect(toSettle(6000, 'expense')).toBe(0);
    expect(toSettle(-2550, 'expense')).toBe(2550);
  });
});

describe('what is sent', () => {
  it('a new payment has the person, the splits and no category', () => {
    const { body, kind } = planSubmit(form({ category_id: 'left over' }));
    expect(kind).toBe('create');
    expect(body).toMatchObject({
      amount: 60,
      payment: { person_id: 'arya' },
      splits: [{ person_id: 'arya', amount: 60 }],
    });
    expect(body).not.toHaveProperty('category_id');
    expect(planSubmit(form({ kind: 'expense' })).body.amount).toBe(-60);
  });

  it('marking sends nothing but the payment, so account, amount and date stay', () => {
    const row = tx({ category_id: 'c1', notes: 'ref 1' });
    const v = {
      ...txFormDefaults({ mode: TxFormMode.Edit, tx: row, baseCurrency: 'EUR', asPayment: true }),
      payment_person_id: 'arya',
    };
    expect(planMark(v, row)).toEqual({
      kind: 'mark',
      id: 't1',
      body: { payment: { person_id: 'arya' }, splits: [{ person_id: 'arya', amount: 60 }] },
    });
  });

  it('an edit keeps the category, and drops a group and parts that no longer mean anything', () => {
    const parts = [{ id: 'p', amount: '60', user_share: '60' }];
    const row = tx({ category_id: 'c1', split_group_id: 'g', parts });
    const { body } = planSubmit(form(), row);
    expect(body).not.toHaveProperty('category_id');
    expect(body).toMatchObject({ split_group_id: null, parts: [] });
  });

  it('turning it back into an expense or income says so', () => {
    const row = tx({ payment: { person_id: 'arya' }, splits: [split('arya', '-60')] });
    const { body } = planSubmit(form({ payment: false }), row);
    expect(body).toMatchObject({ payment: null, splits: [] });
    expect(planSubmit(form({ payment: false }), tx()).body).not.toHaveProperty('payment');
  });

  it('the look-up on Splitwise is told it is a payment', () => {
    expect(matchRowOf(form())).toMatchObject({
      is_payment: true,
      amount: 60,
      splits: [{ person_id: 'arya', amount: 60 }],
    });
    expect(matchRowOf(form({ payment_person_id: '' }))).toBeNull();
    expect(matchRowOf(form({ payment: false, split_enabled: true }))).toBeNull();
  });
});

describe('opening a saved one', () => {
  const open = (row: Transaction, mode = TxFormMode.Edit) =>
    txFormDefaults({ mode, tx: row, baseCurrency: 'EUR', copyAccountId: 'current' });

  it('is the short form when it settled the balance of the sender', () => {
    const row = tx({ payment: { person_id: 'arya' }, splits: [split('arya', '-60.00')] });
    for (const mode of [TxFormMode.Edit, TxFormMode.Duplicate])
      expect(open(row, mode)).toMatchObject({
        payment: true,
        payment_person_id: 'arya',
        payment_several: false,
        splits: [],
        split_enabled: false,
      });
  });

  it('is the list when others were settled, or nobody recorded who sent it', () => {
    const splits = [split('bran', '-60.00')];
    for (const person_id of ['arya', null])
      expect(open(tx({ payment: { person_id }, splits }))).toMatchObject({
        payment_person_id: person_id ?? '',
        payment_several: true,
        splits: [{ person_id: 'bran', amount: '60' }],
      });
  });

  it('an ordinary split stays a split, and a copy of it has none', () => {
    const row = tx({ splits: [split('bran', '-20.00')] });
    expect(open(row)).toMatchObject({ payment: false, split_enabled: true });
    expect(open(row, TxFormMode.Duplicate)).toMatchObject({ payment: false, splits: [] });
  });
});

describe('who a title names', () => {
  it.each([
    ['Transfer from ARYA S', 'arya'],
    ['arya stark lunch', 'arya'],
    ['BRÁN*thanks', 'bran'],
    ['Branch 12 withdrawal', null],
    ['Arya and Bran', null],
    ['Rent', null],
  ])('%s', (title, id) => {
    expect(personInTitle(title, PEOPLE)?.id ?? null).toBe(id);
  });

  it('prefers a full name, and never picks between two people', () => {
    const two = [person('a1', 'Arya Stark'), person('a2', 'Arya Snow')];
    expect(personInTitle('From Arya Snow', two)?.id).toBe('a2');
    expect(personInTitle('From Arya', two)).toBeNull();
  });

  it('gives the payment a title', () => {
    expect(paymentTitle('income', 'Arya')).toBe('Payment from Arya');
    expect(paymentTitle('expense', 'Arya')).toBe('Payment to Arya');
    expect(paymentTitle('income', undefined)).toBe('');
  });
});

describe('in the ledger', () => {
  const ctx: LedgerContext = {
    accounts: new Map(),
    categories: new Map(),
    base: 'EUR',
    rates: null,
    people: new Map(PEOPLE.map((p) => [p.id, p])),
  };
  const view = (over: Partial<Transaction>) => ledgerRow(tx(over), ctx).payment;

  it('names who paid, and whose balance it was when that differs', () => {
    const payment = { person_id: 'arya' };
    expect(view({ payment, splits: [split('arya', '-60')] })).toEqual({
      into: true,
      person: 'Arya Stark',
      settles: null,
    });
    expect(view({ payment, amount: '-60', splits: [split('bran', '60')] })).toEqual({
      into: false,
      person: 'Arya Stark',
      settles: ['Bran'],
    });
    expect(view({ payment: { person_id: null }, splits: [split('bran', '-60')] })).toEqual({
      into: true,
      person: null,
      settles: ['Bran'],
    });
    expect(view({ splits: [split('bran', '-60')] })).toBeNull();
  });

  it('is no split, needs no category and can not be converted again', () => {
    const paid = tx({ payment: { person_id: 'arya' }, splits: [split('arya', '-60')] });
    expect(ledgerRow(paid, ctx).split).toBeNull();
    expect(needsCategory(paid)).toBe(false);
    expect(canChangeKind(paid)).toBe(false);
    expect(canChangeKind(tx())).toBe(true);
  });

  it('lists the people by name, with nothing for the user', () => {
    const paid = tx({ payment: { person_id: 'arya' }, splits: [split('arya', '-60')] });
    expect(splitLines(paid, ctx.people)).toEqual({
      own: null,
      others: [{ id: 's-arya', label: 'Arya Stark', amount: 60 }],
      total: 60,
      people: 1,
    });
  });
});
