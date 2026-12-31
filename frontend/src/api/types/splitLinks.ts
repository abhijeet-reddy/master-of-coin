/** What a split may already be on, and what to do with it on each provider (#365). */
import type { ExpenseParticipantInput } from './models';
import type { SplitProviderType } from './splitIntegration';

/** One transaction as it would be saved. */
export interface SplitMatchRow {
  /** Repeated in the answer. */
  key: string;
  transaction_id?: string;
  title: string;
  /** Signed as it is saved: negative for an expense. */
  amount: number;
  date: string;
  account_id?: string;
  splits?: { person_id: string; amount: number }[];
  /** It is saved as a payment. */
  is_payment?: boolean;
  /** Instead of `account_id` and `splits`, for something someone else paid. */
  paid_by_other?: {
    payer_person_id: string;
    currency?: string;
    total_cost?: number;
    expense_participants?: ExpenseParticipantInput[];
  };
}

export type MatchReason =
  | { kind: 'currency'; converted: string }
  | { kind: 'amount'; difference: string }
  | { kind: 'direction' }
  | { kind: 'people' }
  | { kind: 'shares' }
  /** Later than the split when positive. */
  | { kind: 'date'; days: number };

export interface MatchPerson {
  name: string;
  is_you: boolean;
  paid: string;
  owed: string;
}

/** An expense on the provider that is like the split. */
export interface MatchSuggestion {
  expense_id: string;
  title: string;
  date: string;
  cost: string;
  currency: string;
  expense_url?: string | null;
  exact: boolean;
  reasons: MatchReason[];
  people: MatchPerson[];
}

export type MatchStatus = 'checked' | 'unreachable' | 'linked' | 'blocked';

/** What one provider has for one split. */
export interface ProviderMatches {
  provider_type: SplitProviderType;
  status: MatchStatus;
  message?: string;
  /** Names this answer, so a save can tell whether it still holds. */
  seen?: string;
  /** Null when the user has to pick. */
  preselected: { action: 'link'; expense_id: string } | { action: 'create' } | null;
  /** Best match first. */
  suggestions: MatchSuggestion[];
  /** Expenses that could not be compared, so "nothing like it" would be a guess. */
  not_compared: number;
}

export interface RowMatches {
  key: string;
  providers: ProviderMatches[];
  not_connected: string[];
}

export type SplitLinkAction =
  | { action: 'link'; expense_id: string }
  | { action: 'create' }
  | { action: 'local' }
  | { action: 'review' };

export type SplitLinkInput = SplitLinkAction & {
  provider_type: SplitProviderType;
  seen?: string;
};

/** How a stated choice ended, in the answer to a save. */
export interface SplitLinkResult {
  provider_type: SplitProviderType;
  status: 'synced' | 'local' | 'waiting';
  expense_id?: string;
  detail?: string;
}

/** A choice that no longer fits what is on the provider. Nothing was saved. */
export interface ChangedLink extends ProviderMatches {
  title: string;
  index: number;
  why: 'gone' | 'changed';
}

export type WaitingReason = 'not_asked' | 'unreachable' | 'link_failed' | 'changed';

/** A split that waits for the user, on one provider. */
export interface WaitingLink {
  id: string;
  transaction_id: string;
  title: string;
  amount: string;
  currency: string;
  date: string;
  account_name: string;
  is_debt: boolean;
  provider_type: SplitProviderType;
  reason: WaitingReason;
  detail?: string;
  people: string[];
}

export type WaitingMatches = ProviderMatches & { id: string };

export type ResolveLink = SplitLinkAction & { id: string; seen?: string };

export interface ResolvedLink {
  id: string;
  status: 'synced' | 'local' | 'waiting' | 'changed' | 'gone';
  detail?: string;
}
