/** Every read the budgets feature makes. Keys come from `api/keys`, shared with the shell and v1. */
import { keepPreviousData, useQuery } from '@tanstack/react-query';
import { getAccounts, getAccountsWithArchived } from '@/api/accounts';
import { getBudget, getBudgetRanges, getBudgets } from '@/api/budgets';
import { getCategories } from '@/api/categories';
import { keys } from '@/api/keys';
import { getAllTransactions } from '@/api/transactions';
import type { BudgetFilters, QueryParams } from '@/api/types';
import { dropDeleted, scopeOf, type BudgetScope } from '../lib/budgetScope';

const MINUTE = 60_000;

export const useBudgets = () => useQuery({ queryKey: keys.budgets.list(), queryFn: getBudgets });

export const useBudget = (id: string | undefined) =>
  useQuery({
    queryKey: keys.budgets.detail(id ?? ''),
    queryFn: () => getBudget(id!),
    enabled: !!id,
  });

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

/**
 * The ids to ask GET /transactions for. It answers 404 when any id is gone, so
 * a deleted category or account is left out while others remain. `ready` is
 * false until that can be told.
 */
export function useCountedScope(
  filters: BudgetFilters | undefined
): BudgetScope & { ready: boolean } {
  const { categoryIds, accountIds } = scopeOf(filters);
  const categories = useCategories();
  const accounts = useQuery({
    queryKey: keys.accounts.withArchived,
    queryFn: getAccountsWithArchived,
    enabled: accountIds.length > 1,
  });
  return {
    categoryIds: dropDeleted(categoryIds, categories.data),
    accountIds: dropDeleted(accountIds, accounts.data),
    ready:
      (categoryIds.length < 2 || !categories.isPending) &&
      (accountIds.length < 2 || !accounts.isPending),
  };
}

/** All money out in the budget's current window, newest first, for the pace chart. */
export function usePeriodSpend(
  window: { start: string; end: string } | null,
  filters: BudgetFilters | undefined
) {
  const { categoryIds, accountIds, ready } = useCountedScope(filters);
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
    enabled: !!window && ready,
    placeholderData: keepPreviousData,
  });
}
