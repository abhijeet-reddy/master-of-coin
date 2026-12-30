import type { SplitProviderType } from './splitIntegration';

/** Where a reason for a balance difference is found. */
export enum BalanceReasonKind {
  OnlyOnProvider = 'only_on_provider',
  OnlyHere = 'only_here',
  AmountsDiffer = 'amounts_differ',
}

export enum BalanceReasonCause {
  /** The user chose not to sync it, so it is expected. */
  SyncSkipped = 'sync_skipped',
  SyncFailed = 'sync_failed',
  ExpenseDeleted = 'expense_deleted',
  NotSynced = 'not_synced',
  NotRemoved = 'not_removed',
  NotSplitWithThem = 'not_split_with_them',
  DifferentCurrency = 'different_currency',
}

/** One transaction or expense that is not the same on both sides. Positive: they owe me. */
export interface BalanceReason {
  kind: BalanceReasonKind;
  cause?: BalanceReasonCause;
  title: string;
  date: string;
  transaction_id?: string;
  external_expense_id?: string;
  expense_url?: string;
  /** null when it isn't here in this currency */
  amount: string | null;
  provider_amount: string | null;
  difference: string;
  /** What the last failed sync said */
  error?: string;
}

export interface CurrencyBalanceCheck {
  currency: string;
  balance: string;
  provider_balance: string | null;
  /** The balance here minus the provider's */
  difference: string | null;
  /** Only from the check of one person, and only when they could be worked out */
  reasons?: BalanceReason[];
  /** The part of the difference no reason accounts for */
  unexplained?: string;
}

/** A person's balance here next to the one on Splitwise or SplitPro, never converted. */
export interface BalanceCheck {
  person_id: string;
  person_name: string;
  provider_type: SplitProviderType;
  /** null when the provider's balance is not available */
  matches: boolean | null;
  /** Why the provider's balance is not available */
  unavailable: string | null;
  currencies: CurrencyBalanceCheck[];
  reasons_unavailable?: string;
}
