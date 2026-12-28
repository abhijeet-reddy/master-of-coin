import { useQuery } from '@tanstack/react-query';
import { fetchExchangeRates } from '@/api/exchangeRates';
import { keys } from '@/api/keys';
import type { CurrencyCode } from '@/api/types';
import type { Decimalish, SignDisplay } from './format';
import { convert, rateBetween } from './fx';
import { usePreferences } from './preferences';

const HOUR = 60 * 60_000;

export interface PrimaryEquivalent {
  /** `approx. €41.20 at 1.1765`, or null while the rate loads or when there is none. */
  text: string | null;
  /** The rate lookup has settled without a usable rate. */
  missing: boolean;
  /** The user's primary currency. */
  base: string;
}

/**
 * An amount in another currency, worded in the user's primary currency. Shares the cached
 * rate table with the ledger and the account pages, so many figures cost one request.
 */
export function usePrimaryEquivalent(
  amount: Decimalish,
  currency: string,
  sign: SignDisplay
): PrimaryEquivalent {
  const { fmt, prefs } = usePreferences();
  const base = prefs.default_currency;
  const rates = useQuery({
    queryKey: keys.exchangeRates(base),
    queryFn: () => fetchExchangeRates(base as CurrencyCode),
    staleTime: HOUR,
  });
  const table = rates.data?.conversion_rates ? { base, rates: rates.data.conversion_rates } : null;
  const value = convert(amount, currency, base, table);
  const rate = rateBetween(currency, base, table);
  const text =
    value === null || rate === null
      ? null
      : `approx. ${fmt.money(value, base, { sign })} at ${rate.toFixed(4)}`;
  return { text, missing: text === null && !rates.isPending, base };
}
