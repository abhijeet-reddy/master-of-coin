// Domain model types

import type { CurrencyCode } from './currency';
import type { ValueMethod } from './holding';
import type { SplitProviderType, SplitSyncStatus } from './splitIntegration';
import type { SplitLinkInput, SplitLinkResult } from './splitLinks';

// Account types
export enum AccountType {
  CHECKING = 'CHECKING',
  SAVINGS = 'SAVINGS',
  CREDIT_CARD = 'CREDIT_CARD',
  INVESTMENT = 'INVESTMENT',
  LOAN = 'LOAN',
  CASH = 'CASH',
  DEBT = 'DEBT',
  GIFT_CARD = 'GIFT_CARD',
}

export interface Account {
  id: string;
  name: string;
  account_type: AccountType;
  currency: CurrencyCode;
  balance: number;
  is_active: boolean;
  /** Set when archived: hidden from pickers, still counted in net worth. */
  archived_at?: string | null;
  created_at: string;
  notes?: string;
  value_method?: ValueMethod;
  /** First day it was valued by units. From then on transactions don't tell its history. */
  valued_since?: string | null;
  /** Valued by units: the day of its oldest price. Null when it holds only cash. */
  price_day?: string | null;
  /** Valued by units: a newer price was expected by now. */
  price_old?: boolean;
}

/** An account in `GET /accounts/summary`, with its balance in the summary's currency. */
export interface ConvertedAccount extends Account {
  /** Null when there is no rate for the account's currency. */
  converted_balance: string | null;
  /** What one unit of the account's currency buys; null when there is no rate. */
  rate: string | null;
}

/** `GET /accounts/summary`: totals are in `currency` and leave out `missing_rates` accounts. */
export interface AccountsSummary {
  currency: CurrencyCode;
  net: string;
  assets: string;
  /** Negative or zero. */
  liabilities: string;
  /** Active accounts only. */
  by_type: { account_type: AccountType; total: string }[];
  missing_rates: CurrencyCode[];
  /** Archived accounts included. */
  accounts: ConvertedAccount[];
}

// Category types
export interface Category {
  id: string;
  name: string;
  /** Emoji; null or empty when none was chosen. */
  icon: string | null;
  /** `#RRGGBB`; null or empty when none was chosen. */
  color: string | null;
  parent_id?: string | null;
  is_excluded_from_analysis?: boolean;
}

// Person types
export interface Person {
  id: string;
  name: string;
  email?: string | null;
  phone?: string | null;
  notes?: string | null;
  /** The debt in each currency shared with them; empty when there is none. */
  debts?: CurrencyDebt[];
  transaction_count: number;
  /**
   * The person's split provider mapping. Only the list (GET /people) sends it; there,
   * absent means the person is not linked and a split naming them will not sync.
   */
  split_config?: PersonSplitConfigInfo;
}

/** A person's split provider mapping, inlined into GET /people. */
export interface PersonSplitConfigInfo {
  split_provider_id: string;
  provider_type: SplitProviderType;
  external_user_id: string;
}

/** The debt with a person in one currency. Positive `net`: they owe me. */
export interface CurrencyDebt {
  currency: string;
  owes_me: string;
  i_owe: string;
  net: string;
}

// Transaction split types

/** Split data sent to the API when creating/editing */
export interface TransactionSplitRequest {
  person_id: string;
  person_name?: string;
  amount: string;
}

/** Split data returned from the API (includes server-assigned id) */
export interface TransactionSplitResponse extends TransactionSplitRequest {
  id: string;
  /** It is kept off the person's provider on purpose. */
  sync_skipped?: boolean;
}

/** Alias for backward compatibility - use TransactionSplitResponse for API data */
export type TransactionSplit = TransactionSplitResponse;

// Expense participant in a "paid by others" transaction
export interface ExpenseParticipant {
  name: string;
  external_user_id?: string;
  paid_share: string;
  owed_share: string;
}

// Debt metadata for "paid by others" transactions
export interface DebtMetadata {
  payer_person_id: string;
  payer_person_name: string;
  /** The transaction's currency. Its account is hidden, so it cannot be looked up there. */
  currency: string;
  total_cost: string;
  expense_participants?: ExpenseParticipant[] | null;
}

// Base transaction from API
export interface Transaction {
  id: string;
  user_id: string;
  account_id: string;
  category_id?: string;
  title: string;
  amount: string;
  date: string;
  notes?: string;
  splits?: TransactionSplit[];
  user_share?: string;
  debt_metadata?: DebtMetadata | null;
  transfer_info?: TransferInfo;
  deleted_at?: string;
  permanent_delete_at?: string;
  created_at: string;
  updated_at: string;
  /** The split group this transaction was split by, or null for a free-form split. */
  split_group_id?: string | null;
  /** Trash only: expenses a split provider still has, or may have. Absent when there are none. */
  remaining_expenses?: SplitSyncStatus[];
  /**
   * The parts it is divided into, each with its own category (#348). Empty when it has one
   * category; otherwise `category_id` is the largest part's.
   */
  parts?: TransactionPart[];
  /** Set when it is a payment between the user and other people: not income or spending (#364). */
  payment?: PaymentInfo | null;
  /** In a list filtered by category, what the matching parts of a divided transaction add up to. */
  matched?: { amount: string; user_share: string };
  /** In the answer to a save that had `split_links`: how each of them ended. */
  split_links?: SplitLinkResult[];
}

/** Who sent or received a payment. Null when that was not recorded. */
export interface PaymentInfo {
  person_id: string | null;
}

export interface TransactionPart {
  id: string;
  category_id?: string | null;
  /** Signed like the transaction. */
  amount: string;
  note?: string | null;
  /** What it adds to a budget: its size less its proportion of what others owe. */
  user_share: string;
}

export interface TransactionPartRequest {
  category_id: string | null;
  /** Signed like the transaction. */
  amount: number;
  note?: string;
}

// Transfer metadata attached to transactions that are part of a transfer
export interface TransferInfo {
  transfer_id: string;
  linked_account_id: string;
  linked_account_name: string;
  // Signed amount of the linked (counterpart) leg, as a string. With this
  // transaction's own amount it lets the UI show unequal-leg transfers.
  linked_amount: string;
}

// Enriched transaction
export interface EnrichedTransaction {
  id: string;
  title: string;
  amount: string;
  date: string;
  account: {
    id: string;
    name: string;
    type: AccountType;
    currency: CurrencyCode;
  };
  category?: {
    id: string;
    name: string;
    icon: string;
    is_excluded_from_analysis?: boolean;
  };
  splits?: TransactionSplit[];
  notes?: string;
  user_share?: string;
  debt_metadata?: DebtMetadata | null;
  transfer_info?: TransferInfo;
  deleted_at?: string;
  permanent_delete_at?: string;
  created_at: string;
  updated_at: string;
  /** The split group this transaction was split by, or null for a free-form split. */
  split_group_id?: string | null;
}

// Transfer request/response types
export interface CreateTransferRequest {
  from_account_id: string;
  to_account_id: string;
  from_amount: number;
  to_amount?: number;
  exchange_rate?: number;
  title?: string;
  date: string;
  notes?: string;
  category_id?: string;
}

export interface TransferResponse {
  id: string;
  from_transaction: Transaction;
  to_transaction: Transaction;
  exchange_rate: string;
  created_at: string;
}

// Request to convert an existing transaction into a transfer.
// Direction is inferred from the transaction's amount sign, so it is never sent.
export interface ConvertToTransferRequest {
  account_id: string;
  // When present, LINK this existing transaction on the counterpart account as
  // the other leg instead of creating a new one. Its own amount is kept.
  counterpart_transaction_id?: string;
  // Cross-currency only: the absolute amount on the counterpart account's leg.
  counterpart_amount?: number;
  // Alternative to counterpart_amount for cross-currency conversions.
  exchange_rate?: number;
}

// An existing transaction on the counterpart account offered as the other leg
// when converting a transaction into a transfer.
export interface TransferCandidate {
  id: string;
  title: string;
  amount: string;
  date: string;
}

// Candidate-search response: a capped list plus the TOTAL number of matches, so
// the UI can show "showing 5 of 12". total > candidates.length means truncated.
export interface ConvertCandidatesResponse {
  candidates: TransferCandidate[];
  total: number;
}

export interface CreateTransactionRequest {
  title: string;
  amount: number; // Backend expects f64 (number)
  date: string;
  account_id: string;
  /** `null` only on UPDATE, where it removes the category. */
  category_id?: string | null;
  notes?: string;
  /**
   * The saved split group this transaction is split by.
   *
   * On CREATE, omit it for a free-form split. On UPDATE, send `null` to CLEAR it:
   * the backend distinguishes absent (leave alone) from null (clear), which is why
   * this is `string | null` and not just `string`.
   */
  split_group_id?: string | null;
  splits?: {
    person_id: string;
    amount: number; // Backend expects f64 (number)
  }[];
  /** Two or more parts adding up to `amount`. On UPDATE, `[]` goes back to one category. */
  parts?: TransactionPartRequest[];
  /**
   * Makes it a payment, whose `splits` add up to all of it. On UPDATE, `null` makes it an
   * ordinary transaction again.
   */
  payment?: PaymentInfo | null;
  /** What to do with the split on each provider (#365). */
  split_links?: SplitLinkInput[];
}

// Payer mode for transaction form
export type PayerMode = 'self' | 'other';

// Request for creating a "paid by others" (debt) transaction
export interface CreateDebtTransactionRequest {
  payer_person_id: string;
  currency?: CurrencyCode;
  category_id?: string;
  title: string;
  amount: number;
  date: string;
  notes?: string;
  parts?: TransactionPartRequest[];
  split_links?: SplitLinkInput[];
}

// Request for updating expense details on a debt transaction
export interface UpdateExpenseDetailsRequest {
  total_cost: number;
  expense_participants: ExpenseParticipantInput[];
}

// Input DTO for an expense participant (matches backend ExpenseParticipantInput)
export interface ExpenseParticipantInput {
  name: string;
  external_user_id?: string;
  paid_share: string;
  owed_share: string;
}

// Default values for pre-filling the transaction form (used by duplicate)
export interface TransactionFormDefaultValues {
  title?: string;
  amount?: string;
  transaction_type?: 'income' | 'expense';
  account_id?: string;
  category_id?: string;
  notes?: string;
  payer_mode?: PayerMode;
  payer_person_id?: string;
  payer_currency?: string;
}

export interface UpdateTransactionRequest {
  title?: string;
  amount?: number; // Backend expects f64 (number)
  date?: string;
  account_id?: string;
  /** Absent leaves the category alone; `null` removes it; a value sets it. */
  category_id?: string | null;
  /** Absent leaves the notes alone; `''` empties them. */
  notes?: string;
  /** Absent leaves the group alone; `null` clears it; a value sets it. */
  split_group_id?: string | null;
  /** New expense details of a paid-by-others transaction, saved with the rest. */
  expense_details?: UpdateExpenseDetailsRequest;
  /** Absent leaves the parts alone; `[]` goes back to one category. */
  parts?: TransactionPartRequest[];
  /** Absent leaves it what it is; `null` makes a payment an ordinary transaction again. */
  payment?: PaymentInfo | null;
  /** What to do with the split on each provider (#365). */
  split_links?: SplitLinkInput[];
  splits?: {
    person_id: string;
    amount: number; // Backend expects f64 (number)
  }[];
}

// Budget types
export type BudgetPeriod = 'DAILY' | 'WEEKLY' | 'MONTHLY' | 'QUARTERLY' | 'YEARLY';
export type BudgetStatusType = 'OK' | 'WARNING' | 'EXCEEDED';

/**
 * What a budget counts. A missing or empty list does not narrow it: with no
 * categories it counts all spending outside categories that are excluded from
 * analysis. The single ids are how budgets were stored before lists; read both
 * through `scopeOf`.
 */
export interface BudgetFilters {
  category_ids?: string[];
  account_ids?: string[];
  category_id?: string;
  account_id?: string;
}

/** A stored limit for a span of time (`GET /budgets/:id/ranges`). */
export interface BudgetRange {
  id: string;
  budget_id: string;
  limit_amount: string;
  period: BudgetPeriod;
  /** `YYYY-MM-DD`, inclusive. */
  start_date: string;
  /** `YYYY-MM-DD`, inclusive; null means open ended. */
  end_date: string | null;
}

/**
 * A budget as `GET /budgets` reports it. When a range is active,
 * `active_range` carries the CURRENT PERIOD window (not the stored range
 * dates) and the spending fields are filled in.
 */
export interface Budget {
  id: string;
  user_id?: string;
  name: string;
  filters: BudgetFilters;
  active_range?: BudgetRange | null;
  current_spending?: string | null;
  percentage_used?: number | null;
  /** Negative when over the limit. */
  remaining?: string | null;
  status?: BudgetHealth | null;
  /** Days left in the period, counting today; 0 once it has ended. */
  days_left?: number | null;
  currency?: string | null;
}

export interface CreateBudgetRequest {
  name: string;
  filters: BudgetFilters;
}

export type UpdateBudgetRequest = Partial<CreateBudgetRequest>;

/** Body for `POST /budgets/:id/ranges` and `PUT /budgets/:id/ranges/:rid`. */
export interface BudgetRangeRequest {
  limit_amount: number;
  period: BudgetPeriod;
  start_date: string;
  end_date: string | null;
}

/** Budget health for the current period (snake_case on the wire). */
export enum BudgetHealth {
  OnTrack = 'on_track',
  Warning = 'warning',
  Over = 'over',
}

// Enriched budget status with full details
export interface EnrichedBudgetStatus {
  budget_id: string;
  budget_name: string;
  limit_amount: string;
  current_spending: string;
  percentage: number;
  status: BudgetStatusType;
  period: BudgetPeriod;
  start_date: string;
  end_date?: string;
}

export interface SpendingTrendPoint {
  date: string;
  amount: number;
  month?: string;
}
