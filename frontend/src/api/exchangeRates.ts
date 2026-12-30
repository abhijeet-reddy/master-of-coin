import { apiClient } from './client';

/** `GET /exchange-rates/into`; decimals arrive as strings. */
interface RatesIntoResponse {
  currency: string;
  rates: Record<string, string>;
  missing: string[];
}

export interface RatesInto {
  base: string;
  /** How much `base` one unit of each currency buys. */
  rates: Record<string, number>;
  /** Currencies the server has no rate for right now. */
  missing: string[];
}

/** The server's own rates into `base`, the ones behind net worth and account balances. */
export async function fetchRatesInto(base: string): Promise<RatesInto> {
  const { data } = await apiClient.get<RatesIntoResponse>('/exchange-rates/into', {
    params: { currency: base },
  });
  const rates = Object.fromEntries(
    Object.entries(data.rates).map(([code, rate]) => [code, Number(rate)])
  );
  return { base: data.currency, rates, missing: data.missing };
}
