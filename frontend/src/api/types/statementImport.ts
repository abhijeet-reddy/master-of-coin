/** Statement import types */
import type { CurrencyCode } from './currency';
import type { ConvertToTransferRequest, TransferInfo } from './models';
import type { SplitLinkInput } from './splitLinks';

export interface ParsedTransaction {
  temp_id: string;
  title: string;
  amount: string;
  date: string;
  category_id?: string;
  notes?: string;
  original_currency?: string;
  original_amount?: string;
  is_valid: boolean;
  validation_errors?: string[];
  is_potential_duplicate: boolean;
  duplicate_match?: DuplicateMatch;
  /** Bank rows only: existing transactions this row may already be, best first. */
  matches?: BankMatchCandidate[];
  /** Bank rows only: the bank has not settled this payment yet. */
  is_pending?: boolean;
}

/** An existing transaction with the same amount on the same account. */
export interface BankMatchCandidate {
  transaction_id: string;
  title: string;
  date: string;
  amount: string;
  /** HIGH or MEDIUM on the same day, LOW when the days differ. */
  confidence: DuplicateMatch['confidence'];
  days_apart: number;
  transfer_info?: TransferInfo;
}

export interface DuplicateMatch {
  transaction_id: string;
  confidence: 'HIGH' | 'MEDIUM' | 'LOW';
  matched_on: string[];
  matched_date: string;
}

/** The statements MOC reads as PDF. Must match StatementBank in backend/src/services/statement. */
export enum StatementBank {
  AmexIndia = 'amex_india',
  AxisAccount = 'axis_account',
  Hdfc = 'hdfc',
  HdfcAccount = 'hdfc_account',
  Icici = 'icici',
  IciciAccount = 'icici_account',
  Indusind = 'indusind',
  SbiCard = 'sbi_card',
  YesBank = 'yes_bank',
}

export interface StatementRow {
  date: string;
  title: string;
  /** Money out is negative. */
  amount: string;
  /** The balance printed after it. Only bank account statements have one. */
  balance?: string | null;
}

/** What the statement says it adds up to. Null where it prints no such figure. */
export interface StatementTotals {
  /**
   * On a card the balances are what is owed: opening - credits + debits = closing. In a bank
   * account it is the other way round.
   */
  opening: string | null;
  credits: string | null;
  debits: string | null;
  closing: string | null;
}

export interface Statement {
  bank: StatementBank;
  /** The last digits of the account number, where MOC found one. */
  account?: string | null;
  currency: CurrencyCode;
  from: string | null;
  to: string;
  rows: StatementRow[];
  totals: StatementTotals;
}

/** The problems the dialog does something about. Any other one is only shown. */
export enum StatementProblemCode {
  Locked = 'locked',
  WrongPassword = 'wrong_password',
  NotRecognised = 'not_recognised',
  NewLayout = 'new_layout',
  NotThisBank = 'not_this_bank',
}

export interface StatementProblem {
  code: StatementProblemCode | (string & {});
  message: string;
  bank?: StatementBank;
}

/** `accounts` when the file holds several, each as a statement of its own. */
export type StatementAnswer =
  | { statement: Statement }
  | { accounts: Statement[] }
  | { problem: StatementProblem };

export interface ImportSummary {
  total: number;
  income: number;
  expenses: number;
  duplicates: number;
  invalid: number;
}

export interface ParseResponse {
  success: boolean;
  data: {
    account_id: string;
    transactions: ParsedTransaction[];
    summary: ImportSummary;
  };
  errors?: string[];
}

export interface BulkCreateRequest {
  account_id: string;
  transactions: Array<{
    account_id: string;
    category_id?: string;
    title: string;
    amount: number;
    date: string;
    notes?: string;
    /** Makes the row one side of a transfer; same fields as convert-to-transfer. */
    transfer?: ConvertToTransferRequest;
    /** Shares are magnitudes; the server signs them. Same rules as on POST /transactions. */
    splits?: Array<{ person_id: string; amount: number }>;
    split_group_id?: string;
    /** What to do with the split on each provider (#365). */
    split_links?: SplitLinkInput[];
  }>;
}

export interface BulkCreateResponse {
  success: boolean;
  data: {
    created: number;
    /** How many of the created rows are one side of a transfer. */
    transfers: number;
    failed: number;
    transactions: unknown[]; // TransactionResponse[]
    /** The job that sends the imported splits to the split providers. */
    split_sync_job_id?: string;
  };
}
