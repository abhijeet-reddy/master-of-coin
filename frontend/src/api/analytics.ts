import { apiClient } from './client';
import type {
  CategorySpend,
  MonthlyTotals,
  NetWorthPoint,
  NetWorthTotal,
  SpendingTrendDay,
} from './types/analytics';

/** Null leaves the choice to the server: the user's default currency. */
type AskedCurrency = string | null;

const asked = (currency: AskedCurrency) => (currency ? { currency } : {});

export async function getMonthlyTotals(
  months = 12,
  currency: AskedCurrency = null
): Promise<MonthlyTotals[]> {
  const response = await apiClient.get<MonthlyTotals[]>('/analytics/monthly', {
    params: { months, ...asked(currency) },
  });
  return response.data;
}

export enum HistoryInterval {
  Month = 'month',
  Week = 'week',
}

/** Omitted bounds default server side: `to` = today, `from` = 12 months before `to`. */
export async function getNetWorthHistory(
  params: { from?: string; to?: string; interval?: HistoryInterval } = {},
  currency: AskedCurrency = null
): Promise<NetWorthPoint[]> {
  const response = await apiClient.get<NetWorthPoint[]>('/analytics/net-worth-history', {
    params: { ...params, ...asked(currency) },
  });
  return response.data;
}

export async function getSpendingTrend(
  params: { from: string; to: string },
  currency: AskedCurrency = null
): Promise<SpendingTrendDay[]> {
  const response = await apiClient.get<SpendingTrendDay[]>('/analytics/spending-trend', {
    params: { ...params, ...asked(currency) },
  });
  return response.data;
}

/** Net worth now. */
export async function getNetWorthTotal(currency: AskedCurrency = null): Promise<NetWorthTotal> {
  const response = await apiClient.get<NetWorthTotal>('/analytics/net-worth', {
    params: asked(currency),
  });
  return response.data;
}

/** Spend by category for the current calendar month in the browser's time zone. */
export async function getCategorySpend(currency: AskedCurrency = null): Promise<CategorySpend> {
  const response = await apiClient.get<CategorySpend>('/analytics/category-breakdown', {
    params: { tz: Intl.DateTimeFormat().resolvedOptions().timeZone, ...asked(currency) },
  });
  return response.data;
}
