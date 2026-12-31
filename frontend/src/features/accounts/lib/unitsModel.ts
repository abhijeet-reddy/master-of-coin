/** Words and figures for accounts valued by units. No React, no fetching. */
import {
  HoldingChangeKind,
  HoldingKind,
  PriceSourceType,
  ValueMethod,
  type Account,
  type Holding,
  type HoldingChange,
  type InstrumentMatch,
  type PriceRefreshReport,
} from '@/api/types';
import { DateStyle, toNumber, type Formatters } from '@/lib/format';
import { UNIT_DECIMALS } from '../forms/holdingForm';

export const isUnitAccount = (a: Pick<Account, 'value_method'>) =>
  a.value_method === ValueMethod.Units;

export const KIND_LABEL: Record<HoldingKind, string> = {
  [HoldingKind.Stock]: 'Stock',
  [HoldingKind.Fund]: 'Fund',
  [HoldingKind.Crypto]: 'Crypto',
};

export const SOURCE_NAME: Record<PriceSourceType, string> = {
  [PriceSourceType.Eodhd]: 'EODHD',
  [PriceSourceType.AlphaVantage]: 'Alpha Vantage',
  [PriceSourceType.User]: 'you',
  [PriceSourceType.IndiaExchanges]: 'NSE and BSE',
  [PriceSourceType.Amfi]: 'AMFI',
  [PriceSourceType.Zerodha]: 'Zerodha',
  [PriceSourceType.Cost]: 'your average cost',
};

type Fmt = Pick<Formatters, 'number' | 'date' | 'money'>;

export const formatUnits = (units: string | number, fmt: Pick<Fmt, 'number'>) =>
  fmt.number(units, { maximumFractionDigits: UNIT_DECIMALS });

/** Two decimals, or more when the price has them and they matter: 0.9742, not 0.97. */
export function formatPrice(price: string, currency: string, fmt: Fmt): string {
  const most = toNumber(price) >= 1 ? 4 : UNIT_DECIMALS;
  const digits = Math.min(price.split('.')[1]?.length ?? 0, most);
  return digits <= 2
    ? fmt.money(price, currency)
    : fmt.number(price, {
        style: 'currency',
        currency,
        maximumFractionDigits: digits,
      });
}

export const instrumentKey = (i: Pick<InstrumentMatch, 'symbol' | 'exchange' | 'kind'>) =>
  `${i.symbol}.${i.exchange}.${i.kind}`;

/** Where a price came from and which day it is for. */
export function priceLine(
  h: Pick<Holding, 'price_source' | 'price_day'>,
  fmt: Pick<Fmt, 'date'>
): string {
  const day = fmt.date(h.price_day, DateStyle.Medium);
  switch (h.price_source) {
    case PriceSourceType.User:
      return `Price you typed on ${day}`;
    case PriceSourceType.Zerodha:
      return `Last price ${day}, Zerodha`;
    case PriceSourceType.Cost:
      return 'No market price yet, so this uses what you paid on average';
    default:
      return `Closing price ${day}, ${SOURCE_NAME[h.price_source]}`;
  }
}

/** The status under an account's balance: how fresh its prices are. */
export function pricesLine(
  a: Pick<Account, 'price_day' | 'price_old'>,
  fmt: Pick<Fmt, 'date'>,
  style: DateStyle = DateStyle.DayMonth
): string {
  if (!a.price_day) return 'Cash only';
  const day = fmt.date(a.price_day, style);
  return a.price_old ? `Old price, ${day}` : `Prices from ${day}`;
}

const CHANGE_LABEL: Record<HoldingChangeKind, string> = {
  [HoldingChangeKind.Start]: 'Starting units',
  [HoldingChangeKind.Buy]: 'Bought',
  [HoldingChangeKind.Sell]: 'Sold',
  [HoldingChangeKind.Correction]: 'Corrected',
  [HoldingChangeKind.Cash]: 'Cash corrected',
  [HoldingChangeKind.Vest]: 'Vested',
};

const ISIN = /^[A-Z]{2}[A-Z0-9]{9}\d$/;

/** The symbol, or the name where the symbol is an ISIN nobody knows by heart. */
const shortName = (symbol: string, name: string | null) =>
  ISIN.test(symbol) && name ? name : symbol;

export function changeTitle(c: Pick<HoldingChange, 'kind' | 'symbol' | 'name'>): string {
  if (c.symbol) return `${CHANGE_LABEL[c.kind]}, ${shortName(c.symbol, c.name)}`;
  return c.kind === HoldingChangeKind.Start ? 'Starting cash' : CHANGE_LABEL[c.kind];
}

/** The units after a change, or null while the number can't be read. */
export function unitsAfter(kind: HoldingChangeKind, held: string, typed: string): number | null {
  const n = toNumber(typed);
  if (!Number.isFinite(n) || n < 0) return null;
  const now = toNumber(held);
  const after =
    kind === HoldingChangeKind.Buy ? now + n : kind === HoldingChangeKind.Sell ? now - n : n;
  return Number(after.toFixed(UNIT_DECIMALS));
}

export interface RefreshOutcome {
  ok: boolean;
  title: string;
  description?: string;
}

/** What the Refresh button says when it is done. */
export function refreshOutcome(r: PriceRefreshReport): RefreshOutcome {
  const { updated, failed, by_hand } = r.summary;
  const failures = r.symbols
    .filter((s) => s.error)
    .map((s) => `${shortName(s.symbol, s.name)}: ${s.error}`)
    .join(' ');
  if (failed)
    return {
      ok: false,
      title: updated ? 'Some prices could not be fetched' : 'No new prices',
      description: `${failures} The last price stays.`,
    };
  if (by_hand)
    return {
      ok: false,
      title: 'No new prices',
      description:
        'Add a price source key in Settings, Integrations, or type a price from the holding’s menu.',
    };
  return {
    ok: true,
    title: updated ? 'Prices updated' : 'Prices are up to date',
    description: r.stale_rates.length
      ? `No new exchange rate for ${r.stale_rates.join(', ')}, so the last one is used.`
      : undefined,
  };
}
