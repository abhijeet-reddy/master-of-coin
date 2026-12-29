/**
 * Every query the dashboard reads, one per section, so a slow section never
 * holds up another and a write refetches only what it changed. Keys are shared
 * with the status strip and the rest of the app, so a panel and the strip never
 * fetch the same thing twice.
 */
import { useQuery } from '@tanstack/react-query';
import { getAccounts, getAccountsWithArchived } from '@/api/accounts';
import {
  getCategorySpend,
  getMonthlyTotals,
  getNetWorthHistory,
  getNetWorthTotal,
  HistoryInterval,
} from '@/api/analytics';
import { listBankProviders } from '@/api/bankProviders';
import { getBudgets } from '@/api/budgets';
import { getCategories } from '@/api/categories';
import { fetchExchangeRates } from '@/api/exchangeRates';
import { listProviders } from '@/api/investmentProviders';
import { keys } from '@/api/keys';
import { getTransactions } from '@/api/transactions';
import type { CurrencyCode } from '@/api/types';

const MINUTE = 60_000;
const RECENT_PARAMS = { limit: 10 };
const HISTORY_PARAMS = { interval: HistoryInterval.Month };
export const MONTHS = 12;

export const useNetWorthTotal = () =>
  useQuery({
    queryKey: keys.analytics.netWorthTotal,
    queryFn: getNetWorthTotal,
    staleTime: MINUTE,
  });

/** The latest transactions. Cached like any ledger page, so ledger writes refresh it. */
export const useRecentTransactions = () =>
  useQuery({
    queryKey: keys.transactions.list(RECENT_PARAMS),
    queryFn: () => getTransactions(RECENT_PARAMS),
    select: (page) => page.data,
    staleTime: MINUTE,
  });

export const useBudgetList = () =>
  useQuery({ queryKey: keys.budgets.list(), queryFn: getBudgets, staleTime: MINUTE });

export const useCategorySpend = () =>
  useQuery({
    queryKey: keys.analytics.categorySpend,
    queryFn: getCategorySpend,
    staleTime: MINUTE,
  });

export const useNetWorthHistory = () =>
  useQuery({
    queryKey: keys.analytics.netWorth(HISTORY_PARAMS),
    queryFn: () => getNetWorthHistory(HISTORY_PARAMS),
    staleTime: 5 * MINUTE,
  });

export const useMonthlyTotals = () =>
  useQuery({
    queryKey: keys.analytics.monthly(MONTHS),
    queryFn: () => getMonthlyTotals(MONTHS),
    staleTime: 5 * MINUTE,
  });

export const useAccountList = () => useQuery({ queryKey: keys.accounts.all, queryFn: getAccounts });

/** Archived accounts too, to name the account of a transaction made before it was archived. */
export const useAccountsWithArchived = () =>
  useQuery({ queryKey: keys.accounts.withArchived, queryFn: getAccountsWithArchived });

export const useCategoryList = () =>
  useQuery({ queryKey: keys.categories.all, queryFn: getCategories, staleTime: 5 * MINUTE });

export const useBankProviders = () =>
  useQuery({ queryKey: keys.bankProviders, queryFn: listBankProviders });

export const useInvestmentProviders = () =>
  useQuery({ queryKey: keys.investmentProviders, queryFn: listProviders });

export const useRates = (base: string, enabled: boolean) =>
  useQuery({
    queryKey: keys.exchangeRates(base),
    queryFn: () => fetchExchangeRates(base as CurrencyCode),
    staleTime: 60 * MINUTE,
    enabled,
  });
