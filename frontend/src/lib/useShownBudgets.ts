import type { UseQueryResult } from '@tanstack/react-query';
import { useMemo } from 'react';
import type { Budget } from '@/api/types';
import { usePreferences } from './preferences';
import { shownBudget, useShownCurrency } from './useShownCurrency';

/**
 * A budget query in the currency on show. The server knows limits only in the saved default
 * currency, so limit and spend are converted here with one rate. Forms edit the stored
 * ranges, which this leaves alone.
 */
export function useShownBudgets<T extends Budget | Budget[]>(query: UseQueryResult<T>) {
  const { savedCurrency } = usePreferences();
  const { currency, rate, pending, missing } = useShownCurrency(savedCurrency);
  const data = useMemo(() => {
    if (!query.data || pending) return undefined;
    const shown = { currency, rate, pending, missing };
    return (
      Array.isArray(query.data)
        ? query.data.map((b) => shownBudget(b, shown))
        : shownBudget(query.data, shown)
    ) as T;
  }, [query.data, currency, rate, pending, missing]);
  return { ...query, data, isPending: query.isPending || (!query.isError && pending) };
}
