/** Transactions divided between categories (#348): how their parts are named and counted. */
import type { Category, Transaction } from '@/api/types';
import { toNumber } from '@/lib/format';

/** What a transaction, or a part of one, without a category is called. */
export const UNCATEGORISED_NAME = 'Uncategorised';

type Categories = ReadonlyMap<string, Pick<Category, 'name' | 'color'>>;

export interface PartView {
  id: string;
  name: string;
  color: string | null;
  uncategorised: boolean;
  /** Without its sign. */
  amount: number;
  note: string | null;
}

export const partViews = (tx: Pick<Transaction, 'parts'>, categories: Categories): PartView[] =>
  (tx.parts ?? []).map((p) => {
    const category = p.category_id ? categories.get(p.category_id) : undefined;
    return {
      id: p.id,
      name: category?.name ?? UNCATEGORISED_NAME,
      color: category?.color || null,
      uncategorised: !p.category_id,
      amount: Math.abs(toNumber(p.amount)),
      note: p.note?.trim() || null,
    };
  });

/**
 * Whether a transaction, or a part of it, still needs a category (#369). The same rows as the
 * "Uncategorised" filter finds, less transfers, which have no category on purpose. Nor does a
 * payment (#364).
 */
export const needsCategory = (
  tx: Pick<Transaction, 'category_id' | 'parts' | 'transfer_info' | 'payment'>
): boolean => {
  if (tx.transfer_info || tx.payment) return false;
  return tx.parts?.length ? tx.parts.some((p) => !p.category_id) : !tx.category_id;
};

/**
 * "Groceries", "Groceries + Grooming", "Groceries + 2 more"; null when uncategorised. A part
 * without a category is always named, never counted in the "more".
 */
export function categoryText(
  tx: Pick<Transaction, 'category_id' | 'parts'>,
  categories: Categories
): string | null {
  const names = [...new Set(partViews(tx, categories).map((p) => p.name))];
  if (names.length > 2) {
    const first = names.includes(UNCATEGORISED_NAME) ? UNCATEGORISED_NAME : names[0];
    return `${first} + ${names.length - 1} more`;
  }
  if (names.length) return names.join(' + ');
  return (tx.category_id && categories.get(tx.category_id)?.name) || null;
}

/**
 * What a row adds to the totals of the list it came in: in one filtered by category, only the
 * matching parts of a divided transaction.
 */
export const countedAmount = (tx: Pick<Transaction, 'amount' | 'matched'>): string =>
  tx.matched?.amount ?? tx.amount;

/** One row per part, each with its own category and amount. Others stay as they are. */
export const byPart = (tx: Transaction): Transaction[] =>
  tx.parts?.length
    ? tx.parts.map((p) => ({
        ...tx,
        category_id: p.category_id ?? undefined,
        amount: p.amount,
        parts: undefined,
        matched: undefined,
      }))
    : [tx];
