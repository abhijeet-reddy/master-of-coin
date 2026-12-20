import { apiClient } from './client';
import type { DashboardSummary } from './types';

/**
 * Get dashboard summary with all key metrics. The category breakdown covers
 * the current calendar month in the browser's time zone.
 */
export async function getDashboardSummary(): Promise<DashboardSummary> {
  const response = await apiClient.get<DashboardSummary>('/dashboard', {
    params: { tz: Intl.DateTimeFormat().resolvedOptions().timeZone },
  });
  return response.data;
}
