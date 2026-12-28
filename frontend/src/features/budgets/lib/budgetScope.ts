/** Which categories and accounts a budget counts. */
import type { BudgetFilters } from '@/api/types';

/** An empty list means everything. */
export interface BudgetScope {
  categoryIds: string[];
  accountIds: string[];
}

const idsOf = (list: string[] | undefined, single: string | undefined) =>
  list ?? (single ? [single] : []);

/** Reads the lists, or the single ids that older budgets are stored with. */
export function scopeOf(filters: BudgetFilters | null | undefined): BudgetScope {
  return {
    categoryIds: idsOf(filters?.category_ids, filters?.category_id),
    accountIds: idsOf(filters?.account_ids, filters?.account_id),
  };
}

export const sameIds = (a: string[], b: string[]) =>
  a.length === b.length && a.every((id) => b.includes(id));

type Known = ReadonlyArray<{ id: string }> | undefined;

/** Ids that are not in the loaded list; none while it is still loading. */
export const missingIds = (ids: string[], known: Known) =>
  known ? ids.filter((id) => !known.some((k) => k.id === id)) : [];

/** True when ids were picked and none of them exists any more. */
export const allDeleted = (ids: string[], known: Known) =>
  ids.length > 0 && missingIds(ids, known).length === ids.length;

/** Drops ids that no longer exist, unless that leaves none: no ids would mean everything. */
export function dropDeleted(ids: string[], known: Known): string[] {
  const gone = missingIds(ids, known);
  return gone.length < ids.length ? ids.filter((id) => !gone.includes(id)) : ids;
}
