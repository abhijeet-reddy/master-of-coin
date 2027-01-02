/** PDF statements, pure parts: the supported banks, kinds of files, and the balance check. */
import { StatementBank, type ParsedTransaction, type StatementTotals } from '@/api/types';

/** In the order they are listed to people. */
export const BANK_NAMES: Readonly<Record<StatementBank, string>> = {
  [StatementBank.AmexIndia]: 'American Express India',
  [StatementBank.Hdfc]: 'HDFC Bank',
  [StatementBank.Icici]: 'ICICI Bank',
  [StatementBank.Indusind]: 'IndusInd Bank',
  [StatementBank.SbiCard]: 'SBI Card',
  [StatementBank.YesBank]: 'Yes Bank',
};
export const BANKS = Object.keys(BANK_NAMES) as StatementBank[];

const names = Object.values(BANK_NAMES);
/** "American Express India, ... and Yes Bank" */
export const SUPPORTED_BANKS = `${names.slice(0, -1).join(', ')} and ${names[names.length - 1]}`;

/** What the server takes (`IMPORT_MAX_FILE_SIZE`). */
export const MAX_FILE_BYTES = 5 * 1024 * 1024;

export enum FileKind {
  Pdf = 'pdf',
  Csv = 'csv',
}

/** By name first: some systems give a CSV the type of a spreadsheet, or none. */
export function fileKind({ name, type }: Pick<File, 'name' | 'type'>): FileKind | null {
  const ending = name.toLowerCase().split('.').pop();
  if (ending === 'pdf' || type === 'application/pdf') return FileKind.Pdf;
  if (ending === 'csv' || type === 'text/csv') return FileKind.Csv;
  return null;
}

export enum BalanceLine {
  Opening = 'Opening balance',
  Credits = 'Payments and credits',
  Debits = 'Purchases and charges',
  Closing = 'Closing balance',
}

export interface BalanceFigure {
  label: BalanceLine;
  printed: number;
  /** What the rows give. */
  rows: number;
  /** A figure to look into. */
  off: boolean;
}

export interface BalanceCheck {
  addsUp: boolean;
  /** How far the rows are from the closing balance. */
  by: number;
  closing: number;
  lines: BalanceFigure[];
}

/** Whole cents, so sums are exact. Text that isn't an amount yet counts as nothing. */
const cents = (v: string) => Math.round(Number(v) * 100) || 0;

/**
 * The rows, as the user has them now, against the totals the statement prints. Null when it
 * prints too little to compare with. The same rules as `Statement::check` on the server.
 */
export function checkBalance(
  rows: readonly Pick<ParsedTransaction, 'amount'>[],
  totals: StatementTotals
): BalanceCheck | null {
  if (totals.opening === null || totals.closing === null) return null;
  const amounts = rows.map((r) => cents(r.amount));
  const credits = amounts.filter((a) => a > 0).reduce((sum, a) => sum + a, 0);
  const debits = amounts.filter((a) => a < 0).reduce((sum, a) => sum - a, 0);
  const opening = cents(totals.opening);
  const closing = cents(totals.closing);
  const reached = opening - credits + debits;
  const by = reached - closing;
  // Some banks round the amount due, so less than one is not a missing row.
  const closes = by === 0 || (closing % 100 === 0 && Math.abs(by) < 100);

  const line = (label: BalanceLine, printed: number, own: number, off: boolean) => ({
    label,
    printed: printed / 100,
    rows: own / 100,
    off,
  });
  const moved = (label: BalanceLine, printed: string | null, own: number) =>
    printed === null ? [] : [line(label, cents(printed), own, own !== cents(printed))];
  const movements = [
    ...moved(BalanceLine.Credits, totals.credits, credits),
    ...moved(BalanceLine.Debits, totals.debits, debits),
  ];
  const explained = movements.some((m) => m.off);
  return {
    addsUp: closes && !explained,
    by: by / 100,
    closing: closing / 100,
    lines: [
      line(BalanceLine.Opening, opening, opening, false),
      ...movements,
      // Marked only when nothing above it says where the difference is.
      line(BalanceLine.Closing, closing, reached, !closes && !explained),
    ],
  };
}
