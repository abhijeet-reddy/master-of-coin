/** Transactions divided between categories (#348): how their parts are named and counted. */
import type { Category, Transaction } from '@/api/types';
import { toNumber } from '@/lib/format';

type Categories = ReadonlyMap<string, Pick<Category, 'name' | 'color'>>;

export interface PartView {
  id: string;
  name: string;
  color: string | null;
  /** Without its sign. */
  amount: number;
  note: string | null;
}

export const partViews = (tx: Pick<Transaction, 'parts'>, categories: Categories): PartView[] =>
  (tx.parts ?? []).map((p) => {
    const category = p.category_id ? categories.get(p.category_id) : undefined;
    return {
      id: p.id,
      name: category?.name ?? 'Uncategorised',
      color: category?.color || null,
      amount: Math.abs(toNumber(p.amount)),
      note: p.note?.trim() || null,
    };
  });

/** "Groceries", "Groceries + Grooming", "Groceries + 2 more"; null when uncategorised. */
export function categoryText(
  tx: Pick<Transaction, 'category_id' | 'parts'>,
  categories: Categories
): string | null {
  const names = [...new Set(partViews(tx, categories).map((p) => p.name))];
  if (names.length > 2) return `${names[0]} + ${names.length - 1} more`;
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
