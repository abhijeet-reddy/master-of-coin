/** PDF statements, pure parts: the supported banks, kinds of files, and the balance check. */
import { StatementBank, type ParsedTransaction, type Statement } from '@/api/types';

/** In the order they are listed to people. */
const CARDS = {
  [StatementBank.AmexIndia]: 'American Express India',
  [StatementBank.Hdfc]: 'HDFC Bank',
  [StatementBank.Icici]: 'ICICI Bank',
  [StatementBank.Indusind]: 'IndusInd Bank',
  [StatementBank.SbiCard]: 'SBI Card',
  [StatementBank.YesBank]: 'Yes Bank',
};
const ACCOUNTS = {
  [StatementBank.AxisAccount]: 'Axis Bank',
  [StatementBank.HdfcAccount]: 'HDFC Bank',
  [StatementBank.IciciAccount]: 'ICICI Bank',
};

/** A bank can issue both, so its accounts say what they are. */
export const BANK_NAMES: Readonly<Record<StatementBank, string>> = {
  ...CARDS,
  [StatementBank.AxisAccount]: `${ACCOUNTS[StatementBank.AxisAccount]} account`,
  [StatementBank.HdfcAccount]: `${ACCOUNTS[StatementBank.HdfcAccount]} account`,
  [StatementBank.IciciAccount]: `${ACCOUNTS[StatementBank.IciciAccount]} account`,
};
export const BANKS = Object.keys(BANK_NAMES) as StatementBank[];

/** Whether it is a bank account, and not a credit card. */
export const isAccount = (bank: StatementBank) => bank in ACCOUNTS;

const listed = (names: string[]) =>
  `${names.slice(0, -1).join(', ')} and ${names[names.length - 1]}`;
/** "American Express India, ... and Yes Bank" */
export const SUPPORTED_CARDS = listed(Object.values(CARDS));
export const SUPPORTED_ACCOUNTS = listed(Object.values(ACCOUNTS));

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
  MoneyIn = 'Money in',
  MoneyOut = 'Money out',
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
  /** The rows, by index, whose printed balance doesn't follow from the one before. */
  rowsOff: number[];
}

/** Whole cents, so sums are exact. Text that isn't an amount yet counts as nothing. */
const cents = (v: string) => Math.round(Number(v) * 100) || 0;

/**
 * The rows, as the user has them now, against the totals the statement prints. Null when it
 * prints too little to compare with. The same rules as `Statement::check` on the server.
 */
export function checkBalance(
  rows: readonly Pick<ParsedTransaction, 'amount'>[],
  { bank, totals, rows: printed }: Pick<Statement, 'bank' | 'totals' | 'rows'>
): BalanceCheck | null {
  if (totals.opening === null || totals.closing === null) return null;
  const amounts = rows.map((r) => cents(r.amount));
  const credits = amounts.filter((a) => a > 0).reduce((sum, a) => sum + a, 0);
  const debits = amounts.filter((a) => a < 0).reduce((sum, a) => sum - a, 0);
  const opening = cents(totals.opening);
  const closing = cents(totals.closing);
  const account = isAccount(bank);
  const reached = account ? opening + credits - debits : opening - credits + debits;
  const by = reached - closing;
  // Some card issuers round the amount due, so less than one is not a missing row.
  const rounded = !account && closing % 100 === 0 && Math.abs(by) < 100;
  const closes = by === 0 || rounded;

  const line = (label: BalanceLine, printed: number, own: number, off: boolean) => ({
    label,
    printed: printed / 100,
    rows: own / 100,
    off,
  });
  const moved = (label: BalanceLine, printed: string | null, own: number) =>
    printed === null ? [] : [line(label, cents(printed), own, own !== cents(printed))];
  const movements = [
    ...moved(account ? BalanceLine.MoneyIn : BalanceLine.Credits, totals.credits, credits),
    ...moved(account ? BalanceLine.MoneyOut : BalanceLine.Debits, totals.debits, debits),
  ];
  // The rows under review stand in the order of the statement.
  const after = printed.map((r) => (r.balance == null ? null : cents(r.balance)));
  const rowsOff = amounts.flatMap((amount, i) => {
    const before = i === 0 ? opening : after[i - 1];
    const own = after[i];
    return before != null && own != null && before + amount !== own ? [i] : [];
  });
  const explained = movements.some((m) => m.off);
  return {
    addsUp: closes && !explained && !rowsOff.length,
    by: by / 100,
    closing: closing / 100,
    lines: [
      line(BalanceLine.Opening, opening, opening, false),
      ...movements,
      // Marked only when nothing above it says where the difference is.
      line(BalanceLine.Closing, closing, reached, !closes && !explained),
    ],
    rowsOff,
  };
}
