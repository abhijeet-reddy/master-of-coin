/**
 * FX helpers. Rates come from GET /exchange-rates/into, looked up from each foreign
 * currency directly. Never divide by a rate: the rate service rounds each direction on
 * its own, so an inverted rate gives a different figure from the server's (#297).
 */
import { toNumber, type Decimalish } from './format';

export interface RateTable {
  base: string;
  /** `rates[CUR]` = how much `base` one unit of CUR buys. */
  rates: Record<string, number>;
}

/** Rate to turn one unit of `from` into `to`, or null when `table` does not hold it. */
export function rateBetween(
  from: string,
  to: string,
  table: RateTable | null | undefined
): number | null {
  if (from === to) return 1;
  if (!table || to !== table.base) return null;
  const rate = table.rates[from];
  return rate && Number.isFinite(rate) ? rate : null;
}

/** Convert an amount; null (not 0) when the rate is missing so the UI can say so. */
export function convert(
  amount: Decimalish,
  from: string,
  to: string,
  table: RateTable | null | undefined
): number | null {
  const n = toNumber(amount);
  if (!Number.isFinite(n)) return null;
  const rate = rateBetween(from, to, table);
  return rate === null ? null : n * rate;
}

/**
 * Sum amounts in mixed currencies into `to`. `missing` lists currencies with
 * no rate; their amounts are left out of `total` rather than added unconverted.
 */
export function sumConverted(
  items: { amount: Decimalish; currency: string }[],
  to: string,
  table: RateTable | null | undefined
): { total: number; missing: string[] } {
  let total = 0;
  const missing = new Set<string>();
  for (const it of items) {
    const v = convert(it.amount, it.currency, to, table);
    if (v === null) missing.add(it.currency);
    else total += v;
  }
  return { total, missing: [...missing] };
}
