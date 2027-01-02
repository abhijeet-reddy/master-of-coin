/** Matching a CSV's columns: the best guess, the date order, and the rows they give (#445). */
import {
  DateOrder,
  Direction,
  type CsvLayout,
  type CurrencyCode,
  type StatementRow,
} from '@/api/types';
import type { CsvLine, CsvTable } from './csvTable';
import {
  DATE_ORDERS,
  decimalMark,
  isBlank,
  readAmount,
  readCurrency,
  readDate,
  readDirection,
  sameCurrency,
  toDecimal,
  type CsvAmount,
  type DateReadings,
  type DecimalMark,
} from './csvValues';

export enum AmountShape {
  /** One column, with the direction in its sign or beside it. */
  One = 'one',
  /** Money out and money in apart. */
  Two = 'two',
}

/** What the user picked, by column number. Null is not picked yet. */
export interface ColumnPicks {
  date: number | null;
  order: DateOrder | null;
  description: number | null;
  shape: AmountShape;
  amount: number | null;
  /** What an amount with no minus is. */
  plain: Direction;
  /** The column that says debit or credit, when that decides instead. */
  direction: number | null;
  moneyOut: number | null;
  moneyIn: number | null;
}

/**
 * What is filled in, in one column. Only of the lines with a date and an amount: in a short month
 * there can be more lines around them, and those put other things in it.
 */
const cellsOf = (table: CsvTable, column: number | null) =>
  column === null ? [] : table.rows.map((l) => l.cells[column] ?? '').filter((c) => !isBlank(c));

/** Most of what is in the column reads. */
function mostly(table: CsvTable, column: number, reads: (cell: string) => unknown): boolean {
  const cells = cellsOf(table, column);
  return cells.length > 0 && cells.filter(reads).length >= cells.length * 0.6;
}

// ---- Guessing

/** The first of these words that names one of the columns, and that column. */
function byName(table: CsvTable, columns: number[], words: readonly RegExp[]): number | null {
  for (const word of words) {
    const found = columns.find((c) => word.test(table.header[c]));
    if (found !== undefined) return found;
  }
  return null;
}

const DATE_WORDS = [/^(txn|tran(s|saction)?)\.? date/i, /^date$/i, /completed|booking/i, /date/i];
const TEXT_WORDS = [
  /description|narration|particulars|narrative/i,
  /merchant|payee|counterparty|partner name|details/i,
  /^name|title|memo|remarks|text|reference/i,
];
const OUT_WORDS = [/withdraw|debit|paid out|money out|spent/i, /\b(dr|out)\b/i];
const IN_WORDS = [/deposit|credit|paid in|money in|received/i, /\b(cr|in)\b/i];
const AMOUNT_WORDS = [/^amount/i, /amount|amt/i, /value|sum|total/i];
const BALANCE = /balance/i;

/** A column that holds nothing but debit or credit. */
export function directionColumn(table: CsvTable): number | null {
  const found = table.header.findIndex((_, c) => mostly(table, c, readDirection));
  return found < 0 ? null : found;
}

/** Most movements on an account or a card are money out, and the more common sign says which. */
function guessPlain(table: CsvTable, amount: number | null): Direction {
  const amounts = cellsOf(table, amount).flatMap((c) => readAmount(c) ?? []);
  const minus = amounts.filter((a) => a.negative).length;
  return minus * 2 >= amounts.length && minus > 0 ? Direction.In : Direction.Out;
}

const length = (table: CsvTable, c: number) =>
  cellsOf(table, c).reduce((n, cell) => n + cell.length, 0);

export function guessColumns(table: CsvTable): ColumnPicks {
  const all = table.header.map((_, c) => c);
  const dates = all.filter((c) => mostly(table, c, readDate));
  const date = byName(table, dates, DATE_WORDS) ?? dates[0] ?? null;

  const numbers = all.filter(
    (c) => !dates.includes(c) && !BALANCE.test(table.header[c]) && mostly(table, c, readAmount)
  );
  // A month with nothing paid in leaves that column empty.
  const empty = all.filter((c) => !BALANCE.test(table.header[c]) && !cellsOf(table, c).length);
  const moneyOut = byName(table, [...numbers, ...empty], OUT_WORDS);
  const moneyIn = byName(table, [...numbers, ...empty], IN_WORDS);
  const two = moneyOut !== null && moneyIn !== null && moneyOut !== moneyIn;
  const amount = byName(table, numbers, AMOUNT_WORDS) ?? numbers[0] ?? null;

  const words = all.filter((c) => c !== date && !mostly(table, c, readAmount));
  const texts = words.filter((c) => !dates.includes(c) && cellsOf(table, c).length);
  const filled = texts.filter((c) => cellsOf(table, c).length >= table.rows.length * 0.6);
  const longest = [...texts].sort((a, b) => length(table, b) - length(table, a))[0] ?? null;
  return {
    date,
    order: null,
    description: byName(table, filled, TEXT_WORDS) ?? byName(table, texts, TEXT_WORDS) ?? longest,
    shape: two ? AmountShape.Two : AmountShape.One,
    amount: two ? null : amount,
    plain: guessPlain(table, amount),
    direction: directionColumn(table),
    moneyOut: two ? moneyOut : null,
    moneyIn: two ? moneyIn : null,
  };
}

// ---- Dates that read more than one way

export interface OrderChoice {
  /** The orders to ask about. Empty when there is nothing to ask. */
  options: DateOrder[];
  /** The order the dates are read in, or null while that has to be asked. */
  order: DateOrder | null;
  /** The order to remember. Null when this file doesn't show which it is. */
  known: DateOrder | null;
  /** A date that reads differently in each option. */
  sample: string;
}

const YEARS = 10;
const isRecent = (day: string | undefined) => {
  const age = new Date().getFullYear() - Number(day?.slice(0, 4));
  return !day || (age >= 0 && age <= YEARS);
};

/** Which way the dates read: what the whole column allows, and then what the user says. */
export function chooseOrder(
  table: CsvTable,
  { date, order }: Pick<ColumnPicks, 'date' | 'order'>
): OrderChoice {
  const dates = cellsOf(table, date).flatMap((text) => {
    const days = readDate(text);
    return days ? [{ text, days }] : [];
  });
  const reads = (o: DateOrder) => dates.filter(({ days }) => days[o]).length;
  const all = DATE_ORDERS.filter((o) => reads(o) === dates.length);
  // No order reads them all, so the file doesn't settle it.
  const possible = all.length ? all : DATE_ORDERS.filter(reads);
  // 03/12/26 is hardly from 2003. This never tells a day from a month: the year is the same.
  const recent = possible.filter((o) => dates.every(({ days }) => isRecent(days[o])));
  const fits = recent.length ? recent : possible;
  const same = (a: DateOrder, b: DateOrder) => dates.every(({ days }) => days[a] === days[b]);
  const options = fits.filter((o, i) => !fits.slice(0, i).some((before) => same(before, o)));
  const picked = order && fits.includes(order) ? order : null;
  if (options.length < 2) {
    const proven = fits.length === 1 ? fits[0] : null;
    return { options: [], order: options[0] ?? null, known: picked ?? proven, sample: '' };
  }
  const differs = (days: DateReadings) => new Set(options.map((o) => days[o])).size;
  const sample = dates.reduce((a, b) => (differs(b.days) > differs(a.days) ? b : a)).text;
  return { options, order: picked, known: picked, sample };
}

// ---- Reading the rows

/** A row as MOC will save it. Null is what the picks don't give yet. */
export interface CsvRow {
  date: string | null;
  title: string;
  amount: string | null;
}

/** A line with something on it that is no transaction, or can't be read as one. */
export interface LeftOut {
  line: number;
  text: string;
  why: string;
}

export interface CsvReading {
  rows: CsvRow[];
  leftOut: LeftOut[];
  /** The currency of the file, when all of it is in another one than the account. */
  foreign: string | null;
  /** What every amount counts as, when nothing in the file says which way the money went. */
  oneWay: Direction | null;
}

export const NO_DESCRIPTION = 'No description';
/** Names a column whose codes are about the amount, and not about the purchase abroad. */
const CURRENCY_NAME = /^((account|billing) )?(currency|ccy)( code)?$/i;

const currencyColumn = (table: CsvTable) =>
  table.header.findIndex((name, c) => CURRENCY_NAME.test(name) && mostly(table, c, readCurrency));

const amountColumns = (p: ColumnPicks) =>
  p.shape === AmountShape.Two ? [p.moneyOut, p.moneyIn] : [p.amount];

interface Context {
  picks: ColumnPicks;
  order: OrderChoice;
  currency: CurrencyCode | null;
  currencyAt: number;
  mark: DecimalMark;
  /** Every amount in the money out column has a minus, so it says nothing new. */
  signedOut: boolean;
}

class Unreadable extends Error {}
class OtherCurrency extends Unreadable {
  constructor(readonly currency: string) {
    super(`is in ${currency}`);
  }
}

function amountIn(cells: string[], column: number, c: Context) {
  const text = cells[column] ?? '';
  if (isBlank(text)) return null;
  const amount = readAmount(text);
  const value = amount && toDecimal(amount.digits, c.mark);
  if (!amount || !value) throw new Unreadable('has an amount MOC can’t read');
  const currency = amount.currency ?? readCurrency(cells[c.currencyAt] ?? '');
  if (currency && c.currency && !sameCurrency(currency, c.currency))
    throw new OtherCurrency(currency);
  return { ...amount, value };
}

const signed = (value: string, out: boolean) => (out ? `-${value}` : value);

function oneAmount(cells: string[], c: Context): string | null {
  const { amount, direction, plain } = c.picks;
  if (amount === null) return null;
  const read = amountIn(cells, amount, c);
  if (!read) throw new Unreadable('has no amount');
  let says = read.direction;
  if (!says && direction !== null) {
    says = readDirection(cells[direction] ?? '');
    if (!says) throw new Unreadable('doesn’t say debit or credit');
  }
  // A minus beside "debit" says the same thing twice.
  if (says) return signed(read.value, says === Direction.Out);
  return signed(read.value, (plain === Direction.Out) !== read.negative);
}

function twoAmounts(cells: string[], c: Context): string | null {
  const { moneyOut, moneyIn } = c.picks;
  const nothing = (a: ReturnType<typeof amountIn>) => !a || Number(a.value) === 0;
  const out = moneyOut === null ? null : amountIn(cells, moneyOut, c);
  const into = moneyIn === null ? null : amountIn(cells, moneyIn, c);
  if (out && !nothing(out)) {
    if (into && !nothing(into)) throw new Unreadable('has money in and money out');
    return signed(out.value, c.signedOut || !out.negative);
  }
  if (into) return signed(into.value, into.negative);
  if (out) return out.value;
  if (moneyOut === null || moneyIn === null) return null;
  throw new Unreadable('has no amount');
}

function toRow({ cells }: CsvLine, width: number, c: Context): CsvRow {
  const { picks, order } = c;
  if (cells.slice(width).some(Boolean)) throw new Unreadable('has more columns than names');
  const date = picks.date === null ? undefined : (cells[picks.date] ?? '');
  const days = date ? readDate(date) : null;
  if (date !== undefined && !days) {
    const empty = amountColumns(picks).every((a) => a === null || isBlank(cells[a] ?? ''));
    if (empty) throw new Unreadable('has no date and no amount');
    throw new Unreadable(date ? 'has a date MOC can’t read' : 'has no date');
  }
  const day = days && order.order ? days[order.order] : null;
  if (day === undefined) throw new Unreadable('has a date MOC can’t read');
  const amount = picks.shape === AmountShape.Two ? twoAmounts(cells, c) : oneAmount(cells, c);
  if (amount !== null && Number(amount) === 0) throw new Unreadable('has an amount of 0');
  const title = picks.description === null ? '' : cells[picks.description];
  return { date: day, title: title || NO_DESCRIPTION, amount };
}

/** Set when no amount has a minus, a Dr or a Cr, and no column says it either (#445). */
function oneWay(table: CsvTable, p: ColumnPicks): Direction | null {
  if (p.shape === AmountShape.Two || p.direction !== null) return null;
  const amounts = cellsOf(table, p.amount).flatMap((c) => readAmount(c) ?? []);
  return amounts.length && !amounts.some((a) => a.negative || a.direction) ? p.plain : null;
}

/**
 * Every line of the file, as a row or with why it is none. `currency` is the account's; without
 * an account every currency will do.
 */
export function readCsv(
  table: CsvTable,
  picks: ColumnPicks,
  currency: CurrencyCode | null
): CsvReading & { order: OrderChoice } {
  const order = chooseOrder(table, picks);
  const amounts = (columns: (number | null)[]): CsvAmount[] =>
    columns.flatMap((c) => cellsOf(table, c)).flatMap((cell) => readAmount(cell) ?? []);
  const context: Context = {
    picks,
    order,
    currency,
    currencyAt: currencyColumn(table),
    mark: decimalMark(amounts(amountColumns(picks))),
    signedOut: amounts([picks.moneyOut]).every((a) => a.negative || !Number(a.digits)),
  };
  const width = table.names?.length ?? table.header.length;
  const rows: CsvRow[] = [];
  const leftOut: LeftOut[] = [];
  const others: string[] = [];
  for (const line of table.lines) {
    try {
      rows.push(toRow(line, width, context));
    } catch (e) {
      if (!(e instanceof Unreadable)) throw e;
      if (e instanceof OtherCurrency) others.push(e.currency);
      leftOut.push({
        line: line.line,
        text: line.cells.filter(Boolean).join(', '),
        why: e.message,
      });
    }
  }
  const foreign = (!rows.length && others[0]) || null;
  return { rows, leftOut, foreign, oneWay: oneWay(table, picks), order };
}

/** The rows to review, or null while something still has to be picked. */
export function finishedRows({ rows }: CsvReading): StatementRow[] | null {
  const done = rows.flatMap(({ date, title, amount }) =>
    date !== null && amount !== null ? [{ date, title, amount }] : []
  );
  return rows.length > 0 && done.length === rows.length ? done : null;
}

/** Nothing left to pick, and no column picked twice for the amounts. */
export const allPicked = (p: ColumnPicks) =>
  p.date !== null &&
  p.description !== null &&
  amountColumns(p).every((c) => c !== null) &&
  (p.shape === AmountShape.One || p.moneyOut !== p.moneyIn);

// ---- Remembering

const normal = (name: string) => name.toLowerCase();
/** What MOC knows a file by, or null for one without column names. */
export const headerOf = (table: CsvTable) => table.names?.map(normal) ?? null;

export function findLayout(table: CsvTable, layouts: readonly CsvLayout[]): CsvLayout | undefined {
  const header = headerOf(table);
  return layouts.find(
    (l) => l.header.length === header?.length && l.header.every((name, i) => name === header[i])
  );
}

export function picksOf({ columns: { date, date_order, description, amounts } }: CsvLayout) {
  const one = amounts.kind === 'one' ? amounts : null;
  const two = amounts.kind === 'two' ? amounts : null;
  const picks: ColumnPicks = {
    date,
    order: date_order,
    description,
    shape: two ? AmountShape.Two : AmountShape.One,
    amount: one?.column ?? null,
    plain: one?.plain ?? Direction.Out,
    direction: one?.direction_column ?? null,
    moneyOut: two?.money_out ?? null,
    moneyIn: two?.money_in ?? null,
  };
  return picks;
}

/** What to remember for the next file with these columns, or null when there is nothing to. */
export function layoutOf(table: CsvTable, p: ColumnPicks): CsvLayout | null {
  const header = headerOf(table);
  if (!header || p.date === null || p.description === null) return null;
  const columns = {
    date: p.date,
    date_order: chooseOrder(table, p).known,
    description: p.description,
  };
  if (p.shape === AmountShape.Two)
    return p.moneyOut === null || p.moneyIn === null
      ? null
      : {
          header,
          columns: {
            ...columns,
            amounts: { kind: 'two', money_out: p.moneyOut, money_in: p.moneyIn },
          },
        };
  return p.amount === null
    ? null
    : {
        header,
        columns: {
          ...columns,
          amounts: {
            kind: 'one',
            column: p.amount,
            plain: p.plain,
            direction_column: p.direction,
          },
        },
      };
}

/** Every amount says by itself which way the money went, so there is nothing to ask. */
export const saysDirection = (table: CsvTable, amount: number | null) => {
  const cells = cellsOf(table, amount).flatMap((c) => readAmount(c) ?? []);
  return cells.length > 0 && cells.every((a) => a.direction);
};
