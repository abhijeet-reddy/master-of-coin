/** Dividing a transaction between categories (#348): fields, rules and what is left to assign. */
import { z } from 'zod';
import type { Transaction, TransactionPartRequest } from '@/api/types';
import { toNumber } from '@/lib/format';
import { atMostCents, positive } from './amounts';

/** The server's limits. */
const MAX_PARTS = 50;
const MAX_NOTE = 255;

export const partFields = {
  parts_enabled: z.boolean(),
  /** Checked only while `parts_enabled`, so a half-typed part never blocks a save unseen. */
  parts: z.array(
    z.object({
      category_id: z.string(),
      amount: z.string(),
      note: z.string(),
      /** It was opened without a category (that was deleted), so it may stay that way. */
      uncategorised: z.boolean(),
    })
  ),
};

export type PartValues = z.infer<(typeof partFields)['parts']>[number];

export const blankPart = (category_id = ''): PartValues => ({
  category_id,
  amount: '',
  note: '',
  uncategorised: false,
});

export const partDefaults = (tx: Transaction): PartValues[] =>
  (tx.parts ?? []).map((p) => ({
    category_id: p.category_id ?? '',
    amount: Math.abs(toNumber(p.amount)).toFixed(2),
    note: p.note ?? '',
    uncategorised: !p.category_id,
  }));

const cents = (n: number) => Math.round(n * 100);
const sumCents = (parts: readonly Pick<PartValues, 'amount'>[]) =>
  parts.reduce((s, p) => s + cents(Number(p.amount) || 0), 0);

/** What the parts leave of `total`; negative when they add up to more. */
export const leftToAssign = (total: number, parts: readonly Pick<PartValues, 'amount'>[]): number =>
  (cents(total || 0) - sumCents(parts)) / 100;

/** The last part's amount if it takes what is left, or null when that changes nothing. */
export function restForLast(
  total: number,
  parts: readonly Pick<PartValues, 'amount'>[]
): string | null {
  const rest = leftToAssign(total, parts.slice(0, -1));
  return parts.length > 0 && rest > 0 && leftToAssign(total, parts) !== 0 ? rest.toFixed(2) : null;
}

/** `total` is the transaction's amount without its sign. */
export function checkParts(total: number, parts: readonly PartValues[], ctx: z.RefinementCtx) {
  const refuse = (path: (string | number)[], message: string) =>
    ctx.addIssue({ code: 'custom', path: ['parts', ...path], message });
  let complete = true;
  parts.forEach((p, i) => {
    if (!p.category_id && !p.uncategorised) refuse([i, 'category_id'], 'Pick a category');
    if (!positive(p.amount)) {
      refuse([i, 'amount'], 'Enter an amount above 0');
      complete = false;
    } else if (!atMostCents(p.amount)) {
      refuse([i, 'amount'], 'Amounts go to two decimal places');
      complete = false;
    }
    if (Array.from(p.note.trim()).length > MAX_NOTE)
      refuse([i, 'note'], `Keep the note under ${MAX_NOTE + 1} characters`);
  });
  if (parts.length < 2) refuse([], 'Add at least two parts, or turn this off');
  else if (parts.length > MAX_PARTS) refuse([], `Use at most ${MAX_PARTS} parts`);
  else if (complete && total > 0 && leftToAssign(total, parts) !== 0)
    refuse(
      [],
      `The parts add up to ${(sumCents(parts) / 100).toFixed(2)}, but the amount is ${total.toFixed(2)}`
    );
}

/** The parts to send, signed like the transaction. */
export const partRequests = (
  parts: readonly PartValues[],
  sign: 1 | -1
): TransactionPartRequest[] =>
  parts.map((p) => ({
    category_id: p.category_id || null,
    amount: sign * Number(p.amount),
    ...(p.note.trim() ? { note: p.note.trim() } : {}),
  }));
