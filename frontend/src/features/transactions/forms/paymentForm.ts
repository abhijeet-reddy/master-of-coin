/**
 * Money between the user and other people (#364): fields, rules and what the form works out.
 * A payment is a transaction whose splits add up to all of it.
 */
import { z } from 'zod';
import type { Person, Transaction } from '@/api/types';
import { toNumber } from '@/lib/format';
import type { SplitShare } from './splitForm';

export const paymentFields = {
  payment: z.boolean(),
  /** Who sent or received the money. They don't have to be in the splits. */
  payment_person_id: z.string(),
  /** Off: all of it settles the balance of `payment_person_id`, and `splits` is empty. */
  payment_several: z.boolean(),
};

export interface PaymentValues {
  payment: boolean;
  payment_person_id: string;
  payment_several: boolean;
  kind: 'expense' | 'income';
  amount: string;
  splits: SplitShare[];
}

export const toCents = (v: string | number | null | undefined) =>
  Math.round((Number(v) || 0) * 100);
export const fromCents = (cents: number) => (cents / 100).toFixed(2);

/** Whose balances the payment settles, and with how much. */
export function paymentShares(
  v: Pick<PaymentValues, 'payment_person_id' | 'payment_several' | 'amount' | 'splits'>
): SplitShare[] {
  if (v.payment_several) return v.splits;
  return v.payment_person_id ? [{ person_id: v.payment_person_id, amount: v.amount }] : [];
}

export const whoIsMissing = (kind: PaymentValues['kind']) =>
  kind === 'income' ? 'Pick who sent it' : 'Pick who received it';

/** The rules that look at more than one field. */
export function checkPayment(v: PaymentValues, ctx: z.RefinementCtx): void {
  const refuse = (path: (string | number)[], message: string) =>
    ctx.addIssue({ code: 'custom', path, message });
  if (!v.payment_several) return;
  v.splits.forEach((s, i) => {
    if (s.person_id && v.splits.findIndex((x) => x.person_id === s.person_id) < i)
      refuse(['splits', i, 'person_id'], 'This person is already on the list');
  });
  const assigned = v.splits.reduce((sum, s) => sum + toCents(s.amount), 0);
  if (assigned !== toCents(v.amount))
    refuse(['splits'], 'The amounts must add up to the whole payment');
}

/** The payment fields of a stored transaction, or of a copy of it. */
export function paymentDefaults(
  tx: Transaction,
  asPayment: boolean
): Pick<PaymentValues, 'payment' | 'payment_person_id' | 'payment_several'> {
  const on = asPayment || !!tx.payment;
  const from = tx.payment?.person_id ?? '';
  const settled = tx.splits ?? [];
  const own = settled.length === 1 && settled[0].person_id === from;
  return {
    payment: on,
    payment_person_id: from,
    payment_several: on && settled.length > 0 && !own,
  };
}

/** The title it gets until the user writes one. */
export const paymentTitle = (kind: PaymentValues['kind'], name: string | undefined) =>
  name ? `Payment ${kind === 'income' ? 'from' : 'to'} ${name}` : '';

/** What a person owes the user in one currency, in cents. Negative when the user owes them. */
export const debtCents = (person: Pick<Person, 'debts'> | undefined, currency: string) =>
  toCents(person?.debts?.find((d) => d.currency === currency)?.net);

/**
 * The balance without this transaction. Today's balance already counts one that is saved, in
 * the currency it was saved in.
 */
export function balanceBefore(
  person: Person | undefined,
  currency: string,
  saved?: { tx: Transaction; currency: string }
): number {
  const own =
    saved?.currency === currency
      ? (saved.tx.splits ?? [])
          .filter((s) => s.person_id === person?.id)
          .reduce((sum, s) => sum + toCents(toNumber(s.amount)), 0)
      : 0;
  return debtCents(person, currency) - own;
}

/** Money in brings down what they owe; money out brings down what the user owes. */
export const balanceAfter = (before: number, kind: PaymentValues['kind'], cents: number) =>
  kind === 'income' ? before - cents : before + cents;

/** How much of a balance a payment in this direction can settle. */
export const toSettle = (before: number, kind: PaymentValues['kind']) =>
  Math.max(kind === 'income' ? before : -before, 0);

const words = (text: string) =>
  text
    .normalize('NFD')
    .replace(/\p{M}/gu, '')
    .toLowerCase()
    .split(/[^\p{L}\p{N}]+/u)
    .filter(Boolean);

/**
 * The one person a title names, by first name, or by full name when several share that first
 * name. Null when nobody is named or more than one could be meant: this is only offered,
 * never filled in.
 */
export function personInTitle<T extends Pick<Person, 'name'>>(
  title: string,
  people: readonly T[] | undefined
): T | null {
  const inTitle = ` ${words(title).join(' ')} `;
  const has = (name: string[]) => name.length > 0 && inTitle.includes(` ${name.join(' ')} `);
  const first = (p: T) => words(p.name).slice(0, 1);
  let found = (people ?? []).filter((p) => has(first(p)) && first(p)[0].length > 1);
  const oneName = new Set(found.map((p) => first(p)[0])).size === 1;
  if (found.length > 1 && oneName) found = found.filter((p) => has(words(p.name)));
  return found.length === 1 ? found[0] : null;
}
