/** Every read the budgets feature makes. Keys come from `api/keys`, shared with the shell and v1. */
import { keepPreviousData, useQuery } from '@tanstack/react-query';
import { getAccounts, getAccountsWithArchived } from '@/api/accounts';
import { getBudget, getBudgetRanges, getBudgets } from '@/api/budgets';
import { getCategories } from '@/api/categories';
import { keys } from '@/api/keys';
import { getAllTransactions } from '@/api/transactions';
import type { BudgetFilters, QueryParams, Transaction } from '@/api/types';
import { useShownBudgets } from '@/lib/useShownBudgets';
import { allDeleted, dropDeleted, scopeOf, type BudgetScope } from '../lib/budgetScope';

const MINUTE = 60_000;

const withoutPayments = (rows: Transaction[]) => rows.filter((tx) => !tx.payment);

export const useBudgets = () =>
  useShownBudgets(useQuery({ queryKey: keys.budgets.list(), queryFn: getBudgets }));

export const useBudget = (id: string | undefined) =>
  useShownBudgets(
    useQuery({
      queryKey: keys.budgets.detail(id ?? ''),
      queryFn: () => getBudget(id!),
      enabled: !!id,
    })
  );

/** As stored: limits are in the saved default currency, whatever is on show. */
export const useBudgetRanges = (id: string | undefined) =>
  useQuery({
    queryKey: keys.budgets.ranges(id ?? ''),
    queryFn: () => getBudgetRanges(id!),
    enabled: !!id,
  });

export const useCategories = () =>
  useQuery({ queryKey: keys.categories.all, queryFn: getCategories, staleTime: 5 * MINUTE });

/** Default GET /accounts: archived accounts are left out, so the pickers never offer them. */
export const useAccounts = () => useQuery({ queryKey: keys.accounts.all, queryFn: getAccounts });

/** Archived accounts included: an account missing from this list was deleted. */
export const useAccountsWithArchived = (enabled = true) =>
  useQuery({
    queryKey: keys.accounts.withArchived,
    queryFn: getAccountsWithArchived,
    enabled,
  });

export interface CountedScope extends BudgetScope {
  /** False until it can be told what still exists. */
  ready: boolean;
  /** Every picked category is gone. */
  categoryDeleted: boolean;
  /** Every picked account is gone. */
  accountDeleted: boolean;
  /** Either of the two: there is nothing to ask for. */
  nothingToCount: boolean;
}

/**
 * The ids to ask GET /transactions for. It answers 404 when any id is gone, so
 * a deleted category or account is left out while others remain.
 */
export function useCountedScope(filters: BudgetFilters | undefined): CountedScope {
  const { categoryIds, accountIds } = scopeOf(filters);
  const categories = useCategories();
  const accounts = useAccountsWithArchived(accountIds.length > 0);
  const noCategory = allDeleted(categoryIds, categories.data);
  const noAccount = allDeleted(accountIds, accounts.data);
  // A cached list may predate an item added elsewhere, so read it again before saying so.
  const categoryRecheck = useQuery({
    queryKey: keys.categories.all,
    queryFn: getCategories,
    enabled: noCategory,
    staleTime: 0,
  });
  const accountRecheck = useQuery({
    queryKey: keys.accounts.withArchived,
    queryFn: getAccountsWithArchived,
    enabled: noAccount,
    staleTime: 0,
  });
  const ready =
    (categoryIds.length === 0 || !categories.isPending) &&
    (!noCategory || categoryRecheck.isFetchedAfterMount) &&
    (accountIds.length === 0 || !accounts.isPending) &&
    (!noAccount || accountRecheck.isFetchedAfterMount);
  return {
    categoryIds: dropDeleted(categoryIds, categories.data),
    accountIds: dropDeleted(accountIds, accounts.data),
    ready,
    categoryDeleted: ready && noCategory,
    accountDeleted: ready && noAccount,
    nothingToCount: ready && (noCategory || noAccount),
  };
}

/** All money out in the budget's current window, newest first, for the pace chart. */
export function usePeriodSpend(
  window: { start: string; end: string } | null,
  filters: BudgetFilters | undefined
) {
  const { categoryIds, accountIds, ready, nothingToCount } = useCountedScope(filters);
  const params: QueryParams = {
    start_date: window ? `${window.start}T00:00:00Z` : '',
    end_date: window ? `${window.end}T23:59:59Z` : '',
    sign: 'negative',
    ...(categoryIds.length ? { category_id: categoryIds.join(',') } : {}),
    ...(accountIds.length ? { account_id: accountIds.join(',') } : {}),
  };
  return useQuery({
    queryKey: keys.transactions.complete(params),
    queryFn: () => getAllTransactions(params),
    // A payment to somebody is not spending (#364), so the server doesn't count it either.
    select: withoutPayments,
    enabled: !!window && ready && !nothingToCount,
    placeholderData: keepPreviousData,
  });
}
