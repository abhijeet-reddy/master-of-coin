/** A bank's CSV as a table: its encoding, separator, column names and rows (#445). */
import { isBlank, readAmount, readDate } from './csvValues';

export interface CsvLine {
  /** In the file, from 1. */
  line: number;
  cells: string[];
}

export interface CsvTable {
  /** What to call each column. Those nobody fills at the end are left out. */
  header: string[];
  /** The names as the file has them. Null when it has none, and `header` only counts. */
  names: string[] | null;
  /** Lines with something on them above the column names. */
  skipped: number;
  lines: CsvLine[];
  /** The lines with a date and an amount, which show what a column holds. Never empty. */
  rows: CsvLine[];
}

/** The layout the server reads by itself. */
const FIXED = 'id,time,merchant,type,amount,card';
export const isFixedLayout = (text: string) =>
  text
    .split(/\r?\n|\r/, 1)[0]
    .replace(/[\s"]/g, '')
    .toLowerCase() === FIXED;

/** UTF-8, UTF-16 when the file says so, or else the old Windows encoding. */
export function decode(bytes: ArrayBuffer): string {
  const [a, b] = new Uint8Array(bytes.slice(0, 2));
  if (a === 0xff && b === 0xfe) return new TextDecoder('utf-16le').decode(bytes);
  if (a === 0xfe && b === 0xff) return new TextDecoder('utf-16be').decode(bytes);
  try {
    return new TextDecoder('utf-8', { fatal: true }).decode(bytes);
  } catch {
    return new TextDecoder('windows-1252').decode(bytes);
  }
}

/** One line, without the `="..."` some exports put around numbers to please Excel. */
const clean = (cell: string) =>
  cell
    .trim()
    .replace(/^="(.*)"$/, '$1')
    .replace(/\s+/g, ' ');

function split(text: string, separator: string, quotes = true): CsvLine[] {
  const out: CsvLine[] = [];
  let cells: string[] = [];
  let cell = '';
  let quoted = false;
  let line = 1;
  let start = 1;
  const endLine = () => {
    cells.push(clean(cell));
    if (cells.some(Boolean)) out.push({ line: start, cells });
    cells = [];
    cell = '';
  };
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    const newLine = c === '\n' || (c === '\r' && text[i + 1] !== '\n');
    if (newLine) line++;
    if (quoted) {
      if (c !== '"') cell += c;
      else if (text[i + 1] === '"') cell += text[i++];
      else quoted = false;
    } else if (c === '"' && quotes && !cell.trim()) {
      quoted = true;
      cell = '';
    } else if (c === separator) {
      cells.push(clean(cell));
      cell = '';
    } else if (newLine) {
      endLine();
      start = line;
    } else cell += c;
  }
  // A quote that never closes is part of the text.
  if (quoted) return split(text, separator, false);
  endLine();
  return out;
}

const isAmount = (cell: string) => readAmount(cell) !== null;
const isDate = (cell: string) => readDate(cell) !== null;
/** A date, and an amount in another cell. */
const isRow = ({ cells }: CsvLine) =>
  cells.some((c, i) => isDate(c) && cells.some((d, j) => j !== i && isAmount(d)));

const DATE_NAME = /\b(date|posted|time)\b/i;
const MONEY_NAME =
  /amount|amt|debit|credit|withdraw|deposit|balance|paid|money|value|\b(dr|cr|in|out)\b/i;
/** Column names a bank would use, with no values among them. */
const isHeader = ({ cells }: CsvLine) =>
  !cells.some((c) => isDate(c) || isAmount(c)) &&
  cells.some((c, i) => DATE_NAME.test(c) && cells.some((d, j) => j !== i && MONEY_NAME.test(d)));

const width = ({ cells }: CsvLine) => cells.filter((c) => !isBlank(c)).length;

/** The commonest width of the rows, so that a line of account details isn't taken for one. */
function commonWidth(rows: CsvLine[]): number {
  const counts = new Map<number, number>();
  for (const { cells } of rows) counts.set(cells.length, (counts.get(cells.length) ?? 0) + 1);
  return [...counts].sort((a, b) => b[1] - a[1])[0][0];
}

function lastIndex<T>(items: T[], test: (item: T, i: number) => boolean): number {
  let i = items.length - 1;
  while (i >= 0 && !test(items[i], i)) i--;
  return i;
}

/** The line with the column names: the last one before the rows that looks like it. */
function findNames(all: CsvLine[], firstRow: number): number {
  const named = lastIndex(all.slice(0, firstRow), isHeader);
  if (named >= 0) return named;
  // Other words, or another language: the line above the rows, if it holds only text.
  const above = all[firstRow - 1];
  const onlyText = !!above && !above.cells.some((c) => isDate(c) || isAmount(c));
  return onlyText && width(above) >= 3 ? firstRow - 1 : -1;
}

function toTable(all: CsvLine[]): CsvTable | null {
  const rows = all.filter(isRow);
  if (!rows.length) return null;
  const common = commonWidth(rows);
  const firstRow = all.findIndex((l) => l.cells.length === common && isRow(l));
  const at = findNames(all, firstRow);
  const names = at >= 0 ? all[at].cells : null;
  const lines = all.slice(names ? at + 1 : firstRow);
  const columns = names ?? all[firstRow].cells;
  const last = lastIndex(columns, (name, i) => !!(names && name) || lines.some((l) => l.cells[i]));
  return {
    header: columns.slice(0, last + 1).map((name, i) => (names && name) || `Column ${i + 1}`),
    names,
    skipped: names ? at : firstRow,
    lines,
    rows: lines.filter(isRow),
  };
}

const SEPARATORS = [',', ';', '\t', '|'];
/** Enough lines to tell the separator by. */
const SAMPLE = /^(?:[^\n]*\n){0,300}/;

/** The table in a CSV, or null when no line has both a date and an amount. */
export function readTable(text: string): CsvTable | null {
  const sample = (text.length > 50_000 && SAMPLE.exec(text)?.[0]) || text;
  const tries = SEPARATORS.map((separator) => {
    const rows = split(sample, separator).filter(isRow);
    return { separator, rows: rows.length, cells: rows.reduce((n, r) => n + r.cells.length, 0) };
  });
  const [best] = tries.sort((a, b) => b.rows - a.rows || b.cells - a.cells);
  return toTable(split(text, best.separator));
}
