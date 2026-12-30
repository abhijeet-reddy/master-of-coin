import { useQuery } from '@tanstack/react-query';
import { fetchRatesInto } from '@/api/exchangeRates';
import { keys } from '@/api/keys';

const MINUTE = 60_000;

/**
 * Rates into `base`, for `lib/fx`. Every converted figure reads this one cached table. A
 * table with a rate missing goes stale sooner, so a passing outage does not last an hour.
 */
export const useRates = (base: string, enabled = true) =>
  useQuery({
    queryKey: keys.exchangeRates(base),
    queryFn: () => fetchRatesInto(base),
    staleTime: (query) => (query.state.data?.missing.length ? MINUTE : 60 * MINUTE),
    enabled,
  });
