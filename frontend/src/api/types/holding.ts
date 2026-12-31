/** Investment accounts valued by units x market price. Units and money are decimal strings. */
import type { CurrencyCode } from './currency';
import type { InvestmentProviderType } from './investmentProvider';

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
  Vest = 'VEST',
}

export enum PriceSourceType {
  Eodhd = 'EODHD',
  AlphaVantage = 'ALPHA_VANTAGE',
  /** Typed by the user. */
  User = 'USER',
  /** The daily price files of the NSE and the BSE. */
  IndiaExchanges = 'INDIA_EXCHANGES',
  /** India's mutual fund prices. */
  Amfi = 'AMFI',
  /** The last price Zerodha gave with the units. */
  Zerodha = 'ZERODHA',
  /** The average price paid, for want of any other. */
  Cost = 'COST',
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
  /** What one unit cost on average, when a provider reports it. */
  average_price: string | null;
}

export interface HoldingChange {
  id: string;
  holding_id: string | null;
  symbol: string | null;
  name: string | null;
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
  /** Units still to arrive, soonest first. In no balance. */
  vests: Vest[];
  has_price_key: boolean;
  /** The provider the units come from. They can't be changed by hand then. */
  synced_from: InvestmentProviderType | null;
}

/** Units that arrive on a later day, not answered yet. */
export interface Vest {
  id: string;
  holding_id: string;
  symbol: string;
  grant_name: string | null;
  day: string;
  units: string;
  /** "Not yet" was answered: the day to ask again. */
  ask_again_on: string | null;
  /** Its day has come, so the user is asked how many arrived. */
  due: boolean;
}

/** `GET /vests/due` */
export interface DueVest extends Vest {
  account_id: string;
  account_name: string;
  currency: CurrencyCode;
  /** The cash recorded in the account. */
  cash: string;
}

export interface VestRequest {
  /** Absent for a new one. */
  id?: string;
  day: string;
  units: string;
  grant_name?: string;
}

export type VestAnswer =
  /** `cash` is the account's new total. Absent leaves it as it is. */
  | { answer: 'RECEIVED'; units: string; cash?: string }
  | { answer: 'NOT_YET'; ask_again_on: string }
  | { answer: 'NOT_VESTED' };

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
