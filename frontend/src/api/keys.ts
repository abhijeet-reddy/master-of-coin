/**
 * Query key factory. Every query key in the app comes from here so
 * invalidation is consistent: `invalidateQueries({ queryKey: keys.accounts.all })`
 * refreshes every accounts query.
 */
import type { QueryParams } from './types';
import type { ListJobsParams } from './jobs';

export const keys = {
  me: ['auth', 'me'] as const,
  version: ['version'] as const,
  preferences: ['preferences'] as const,
  /** The columns of bank files the user has matched. */
  csvLayouts: ['csv-layouts'] as const,
  accounts: {
    all: ['accounts'] as const,
    /** Active and archived; the accounts page. */
    withArchived: ['accounts', 'with-archived'] as const,
    /** Converted by the server, so it is read again when the currency on show changes. */
    summary: (currency: string) => ['accounts', 'summary', currency] as const,
    detail: (id: string) => ['accounts', id] as const,
    /** Under accounts, so every account write reads it again. */
    dueVests: ['accounts', 'vests-due'] as const,
    holdings: (id: string) => ['accounts', id, 'holdings'] as const,
    valueHistory: (id: string, days: number) => ['accounts', id, 'value-history', days] as const,
  },
  transactions: {
    all: ['transactions'] as const,
    list: (filters: QueryParams) => ['transactions', filters] as const,
    /** Every matching row, all pages. */
    complete: (filters: QueryParams) => ['transactions', 'complete', filters] as const,
    detail: (id: string) => ['transactions', id] as const,
    trash: ['transactions', 'trash'] as const,
  },
  budgets: {
    all: ['budgets'] as const,
    list: (params?: { active?: boolean }) => ['budgets', params ?? {}] as const,
    detail: (id: string) => ['budgets', id] as const,
    ranges: (id: string) => ['budgets', id, 'ranges'] as const,
  },
  categories: {
    all: ['categories'] as const,
    detail: (id: string) => ['categories', id] as const,
  },
  people: {
    all: ['people'] as const,
    detail: (id: string) => ['people', id] as const,
    splitConfig: (id: string) => ['people', id, 'split-config'] as const,
    /** Everyone's balance against Splitwise or SplitPro; a transaction write can change it. */
    balanceChecks: ['people', 'balance-checks'] as const,
    balanceCheck: (id: string) => ['people', id, 'balance-check'] as const,
  },
  splitGroups: {
    all: ['split-groups'] as const,
    detail: (id: string) => ['split-groups', id] as const,
    config: (id: string) => ['split-groups', id, 'config'] as const,
    providerGroups: (providerId: string) =>
      ['split-groups', 'provider-groups', providerId] as const,
  },
  jobs: {
    all: ['jobs'] as const,
    list: (params?: ListJobsParams) => ['jobs', params ?? {}] as const,
    detail: (id: string) => ['jobs', 'detail', id] as const,
  },
  schedules: {
    all: ['schedules'] as const,
    detail: (id: string) => ['schedules', id] as const,
  },
  analytics: {
    all: ['analytics'] as const,
    /** `currency` is the one picked in the header; null for the user's default. */
    monthly: (months: number, currency: string | null) =>
      ['analytics', 'monthly', months, currency] as const,
    netWorthTotal: (currency: string | null) => ['analytics', 'net-worth-total', currency] as const,
    categorySpend: (currency: string | null) =>
      ['analytics', 'category-breakdown', currency] as const,
    netWorth: (params: object, currency: string | null) =>
      ['analytics', 'net-worth', params, currency] as const,
    spendingTrend: (params: object, currency: string | null) =>
      ['analytics', 'spending-trend', params, currency] as const,
  },
  priceSources: ['price-sources'] as const,
  /** What typed units and cash add up to. */
  valuePreview: (params: object) => ['value-preview', params] as const,
  exchangeRates: (base: string) => ['exchangeRates', base] as const,
  apiKeys: ['api-keys'] as const,
  integrations: ['integrations'] as const,
  bankProviders: ['bank-providers'] as const,
  /** Bank balances compared with the ledger; a transaction write can change any of them. */
  bankBalances: ['bank-providers', 'balance'] as const,
  bankBalance: (providerId: string) => ['bank-providers', 'balance', providerId] as const,
  investmentProviders: ['investment-providers'] as const,
  /** Every split's sync status; a transaction write can change any of them. */
  splitSync: ['splits'] as const,
  /** Expenses like a split that is not saved yet. */
  splitMatches: (row: string) => ['split-matches', row] as const,
  splitLinks: {
    /** Splits that wait for a choice. */
    all: ['split-links'] as const,
    matches: (ids: string[]) => ['split-link-matches', ids] as const,
  },
  splitSyncStatus: (splitId: string) => ['splits', splitId, 'sync-status'] as const,
} as const;
