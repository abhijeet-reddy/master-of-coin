/** Dates and amounts as banks write them in a CSV (#445). Text in, text out: no rounding. */
import { CurrencyCode, DateOrder, Direction } from '@/api/types';

export const DATE_ORDERS = Object.values(DateOrder);
/** The day a date gives for each order it can be read in. */
export type DateReadings = Partial<Record<DateOrder, string>>;

const MONTHS = ['jan', 'feb', 'mar', 'apr', 'may', 'jun', 'jul', 'aug', 'sep', 'oct', 'nov', 'dec'];
const TIME = String.raw`(?:[T ,]+\d{1,2}[:.]\d{2}.*)?$`;
const YEAR_FIRST = new RegExp(String.raw`^(\d{4})[-/. ](\d{1,2})[-/. ](\d{1,2})${TIME}`);
const COMPACT = /^((?:19|20)\d{2})(\d{2})(\d{2})$/;
const NUMBERS = new RegExp(String.raw`^(\d{1,2})[-/. ](\d{1,2})[-/. ](\d{4}|\d{2})${TIME}`);
const DAY_MONTH = new RegExp(
  String.raw`^(\d{1,2})[-/. ]*([a-z]{3,9})\.?[-/., ']*(\d{4}|\d{2})${TIME}`,
  'i'
);
const MONTH_DAY = new RegExp(String.raw`^([a-z]{3,9})\.?[- ]*(\d{1,2}),?[- ]+(\d{4})${TIME}`, 'i');

function iso(year: string, month: string | number, day: string): string | undefined {
  const text = `${year}-${String(month).padStart(2, '0')}-${day.padStart(2, '0')}`;
  const date = new Date(`${text}T00:00:00Z`);
  // A 31 June would roll over into July.
  return !Number.isNaN(date.getTime()) && date.toISOString().startsWith(text) ? text : undefined;
}

/** A year of two digits that a bank statement could be from. */
function century(year: string): string {
  const full = 2000 + Number(year);
  const now = new Date().getFullYear();
  return full <= now + 1 && full >= now - 25 ? String(full) : '';
}
const fullYear = (year: string) => (year.length === 4 ? year : century(year));

const always = (day: string | undefined): DateReadings | null =>
  day ? { [DateOrder.Dmy]: day, [DateOrder.Mdy]: day, [DateOrder.Ymd]: day } : null;

function named(day: string, name: string, year: string) {
  const month = MONTHS.indexOf(name.slice(0, 3).toLowerCase()) + 1;
  return month ? always(iso(fullYear(year), month, day)) : null;
}

/** Every way to read a date, or null when it isn't one. A time after it is left off. */
export function readDate(text: string): DateReadings | null {
  let m = YEAR_FIRST.exec(text) ?? COMPACT.exec(text);
  if (m) return always(iso(m[1], m[2], m[3]));
  if ((m = DAY_MONTH.exec(text))) return named(m[1], m[2], m[3]);
  if ((m = MONTH_DAY.exec(text))) return named(m[2], m[1], m[3]);
  if (!(m = NUMBERS.exec(text))) return null;
  const [, a, b, c] = m;
  const readings = Object.entries({
    [DateOrder.Dmy]: iso(fullYear(c), b, a),
    [DateOrder.Mdy]: iso(fullYear(c), a, b),
    [DateOrder.Ymd]: c.length === 2 ? iso(fullYear(a.padStart(2, '0')), b, c) : undefined,
  }).filter(([, day]) => day);
  return readings.length ? (Object.fromEntries(readings) as DateReadings) : null;
}

export interface CsvAmount {
  /** As written, without the sign, the currency and spaces. */
  digits: string;
  negative: boolean;
  /** From a Dr or Cr written with it. */
  direction: Direction | null;
  /** A currency code, or `$` when it could be one of several. */
  currency: string | null;
}

const SYMBOLS: Readonly<Record<string, string>> = {
  '€': CurrencyCode.EUR,
  '£': CurrencyCode.GBP,
  '₹': CurrencyCode.INR,
  RS: CurrencyCode.INR,
  '¥': CurrencyCode.JPY,
  US$: CurrencyCode.USD,
  A$: CurrencyCode.AUD,
  AU$: CurrencyCode.AUD,
  C$: CurrencyCode.CAD,
  CA$: CurrencyCode.CAD,
  $: '$',
};
const DOLLARS: readonly string[] = [CurrencyCode.USD, CurrencyCode.AUD, CurrencyCode.CAD];
const CODES = new Set(Intl.supportedValuesOf('currency'));

/** The currency written like this, or null when it isn't one. */
export function readCurrency(text: string): string | null {
  const name = text.trim().toUpperCase();
  return SYMBOLS[name] ?? (CODES.has(name) ? name : null);
}

export const sameCurrency = (written: string, account: string) =>
  written === account || (written === '$' && DOLLARS.includes(account));

/** Nothing, or the dashes some banks print for nothing. */
export const isBlank = (text: string) => /^[\s\-–—]*$/.test(text);

/** `₹1,25,000.00`, `-€12.34`, `(500.00)`, `500.00-`, `1.250,00 EUR`, `500.00 Dr`. */
export function readAmount(text: string): CsvAmount | null {
  let rest = text.replace(/[−–—]/g, '-').replace(/[\s'’]+/g, '');
  const brackets = /^\((.+)\)$/.exec(rest);
  if (brackets) rest = brackets[1];
  const mark = /(?:^|[\d.)])(dr|cr)\.?$/i.exec(rest)?.[1];
  if (mark) rest = rest.replace(/(dr|cr)\.?$/i, '');
  const symbols = rest.match(/rs\.?|[^\d.,+()-]+/gi) ?? [];
  if (symbols.length > 1) return null;
  const symbol = symbols[0] ?? '';
  const currency = readCurrency(symbol.replace('.', ''));
  if (symbol && !currency) return null;
  rest = rest.replace(symbol, '');
  const m = /^([+-]?)([\d.,]*\d[\d.,]*)(-?)$/.exec(rest);
  if (!m || (m[1] && m[3])) return null;
  return {
    digits: m[2],
    negative: !!brackets !== (m[1] === '-' || m[3] === '-'),
    direction: mark ? (mark.toLowerCase() === 'dr' ? Direction.Out : Direction.In) : null,
    currency,
  };
}

export enum DecimalMark {
  Point = '.',
  Comma = ',',
}
const WRITTEN = {
  [DecimalMark.Point]: /^(\d*|\d{1,3}(,\d{2,3})*,\d{3})(\.\d*)?$/,
  [DecimalMark.Comma]: /^(\d*|\d{1,3}(\.\d{3})+)(,\d*)?$/,
};

/** `1,25,000.50` as `125000.50`, or null when the commas and points don't fit a number. */
export function toDecimal(digits: string, mark: DecimalMark): string | null {
  if (!WRITTEN[mark].test(digits)) return null;
  const thousands = mark === DecimalMark.Point ? /,/g : /\./g;
  const [whole, cents] = digits.replace(thousands, '').split(mark);
  return `${whole.replace(/^0+(?=\d)/, '') || '0'}${cents ? `.${cents}` : ''}`;
}

/** The mark that reads the most of a file's amounts. */
export function decimalMark(amounts: readonly CsvAmount[]): DecimalMark {
  const reads = (mark: DecimalMark) => amounts.filter((a) => toDecimal(a.digits, mark)).length;
  return reads(DecimalMark.Comma) > reads(DecimalMark.Point)
    ? DecimalMark.Comma
    : DecimalMark.Point;
}

/**
 * Words for money that comes back. A shop can have them in its name, so this only picks the rows
 * to ask about.
 */
export const readsLikeMoneyIn = (title: string) =>
  /refund|reversal|reversed|cash ?back|(payment|pymt).*(received|thank)|received.*payment/i.test(
    title
  );

/** What a cell that only says debit or credit means. */
export function readDirection(text: string): Direction | null {
  if (/^(dr|d|debit|debited|withdrawal|out)\.?$/i.test(text)) return Direction.Out;
  if (/^(cr|c|credit|credited|deposit|in)\.?$/i.test(text)) return Direction.In;
  return null;
}
