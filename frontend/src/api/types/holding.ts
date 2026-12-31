/** Investment accounts valued by units x market price. Units and money are decimal strings. */
import type { CurrencyCode } from './currency';

export enum ValueMethod {
  /** The sum of the account's transactions: entered by hand or synced. */
  Ledger = 'LEDGER',
  Units = 'UNITS',
}

export enum HoldingKind {
  Stock = 'STOCK',
  Fund = 'FUND',
  Crypto = 'CRYPTO',
}

export enum HoldingChangeKind {
  Start = 'START',
  Buy = 'BUY',
  Sell = 'SELL',
  Correction = 'CORRECTION',
  Cash = 'CASH',
}

export enum PriceSourceType {
  Eodhd = 'EODHD',
  AlphaVantage = 'ALPHA_VANTAGE',
  /** Typed by the user. */
  User = 'USER',
}

/** A stock, fund or coin as the search returned it. */
export interface InstrumentMatch {
  symbol: string;
  exchange: string;
  name: string;
  kind: HoldingKind;
  /** A supported currency, or `GBX` for a price quoted in pence. */
  price_currency: string;
}

export interface InstrumentSearch {
  matches: InstrumentMatch[];
  /** What was typed, read as a symbol. */
  typed: InstrumentMatch[];
  /** Why there are no matches, when the search could not run. */
  note: string | null;
}

export interface InstrumentPrice {
  price: string | null;
  price_currency: CurrencyCode;
  day: string | null;
  source: PriceSourceType | null;
  /** Why there is no price. */
  problem: string | null;
}

export interface ValuePreview {
  value: string;
  total: string;
}

export interface Holding {
  id: string;
  symbol: string;
  exchange: string;
  name: string;
  kind: HoldingKind;
  units: string;
  price: string;
  price_currency: CurrencyCode;
  price_day: string;
  price_source: PriceSourceType;
  price_old: boolean;
  price_error: string | null;
  /** In the account's currency. */
  value: string;
}

export interface HoldingChange {
  id: string;
  holding_id: string | null;
  symbol: string | null;
  day: string;
  kind: HoldingChangeKind;
  units: string;
  cash_amount: string;
  note: string | null;
}

/** `GET /accounts/:id/holdings`, and the answer to every write on them. */
export interface AccountHoldings {
  method: ValueMethod;
  currency: CurrencyCode;
  total: string;
  cash: string;
  holdings: Holding[];
  /** Newest first. */
  changes: HoldingChange[];
  has_price_key: boolean;
}

export interface HoldingRequest extends InstrumentMatch {
  units: string;
  /** Only when no market price could be fetched. */
  price?: string;
}

export interface StartUnitsRequest {
  cash?: string;
  holdings: HoldingRequest[];
}

export interface AddHoldingRequest extends HoldingRequest {
  day: string;
  /** Paid from the account's cash. */
  cash?: string;
}

interface MoveRequest {
  holding_id: string;
  units: string;
  day: string;
}

export type HoldingChangeRequest =
  | (MoveRequest & { kind: HoldingChangeKind.Buy | HoldingChangeKind.Sell; cash?: string })
  /** `units` is the new total. */
  | (MoveRequest & { kind: HoldingChangeKind.Correction })
  /** `cash` is the new total. */
  | { kind: HoldingChangeKind.Cash; cash: string; day: string };

export interface ValueHistory {
  currency: CurrencyCode;
  points: { day: string; value: string }[];
}

export enum PriceRefreshStatus {
  Updated = 'UPDATED',
  UpToDate = 'UP_TO_DATE',
  Failed = 'FAILED',
  ByHand = 'BY_HAND',
}

/** The result of a price refresh, from the button or the daily job. */
export interface PriceRefreshReport {
  summary: { updated: number; up_to_date: number; failed: number; by_hand: number };
  symbols: {
    symbol: string;
    exchange: string;
    name: string;
    status: PriceRefreshStatus;
    error: string | null;
  }[];
  stale_rates: CurrencyCode[];
}

/** `GET /price-sources`. Never the key itself. */
export interface PriceSource {
  source: PriceSourceType;
  name: string;
  has_key: boolean;
  added_at: string | null;
}
