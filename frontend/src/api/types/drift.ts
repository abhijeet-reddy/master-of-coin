// Drift detection types

import type { JobStatus } from './jobs';
import type { SplitProviderType } from './splitIntegration';

/** Request to start a drift detection job */
export interface DriftDetectionRequest {
  start_date: string;
  end_date: string;
}

/** Response from GET /drift-detection/:job_id */
export interface DriftDetectionJobResponse {
  job_id: string;
  status: JobStatus;
  created_at: string;
  started_at?: string;
  completed_at?: string;
  result?: DriftReport;
  error?: string;
}

/** Full drift report returned when job completes */
export interface DriftReport {
  summary: DriftSummary;
  drifted: DriftedItem[];
  missing_on_external: MissingOnExternal[];
  missing_on_local: MissingOnLocal[];
}

/**
 * Names one item of a report: its transaction, or its expense when it is missing locally. A
 * transaction split across providers can have an item for each.
 */
export type DriftItemRef =
  | { transaction_id: string; provider_type?: SplitProviderType }
  | { external_expense_id: string; provider_type?: SplitProviderType };

/** Aggregate counts from drift detection. Ignored items count only under `ignored`. */
export interface DriftSummary {
  total_local: number;
  total_external: number;
  synced: number;
  drifted: number;
  missing_on_external: number;
  missing_on_local: number;
  ignored?: number;
}

/** A transaction that exists on both sides but with different data */
export interface DriftedItem {
  transaction_id: string;
  transaction_title: string;
  transaction_date: string;
  local_amount: string;
  /** The whole expense, when it differs from local_amount: paid by others, or part of a payment */
  local_total?: string;
  /** Both currencies are missing in reports from before they were compared */
  local_currency?: string;
  external_expense_id: string;
  external_description: string;
  external_cost: string;
  external_currency?: string;
  external_date: string;
  local_splits: LocalSplitInfo[];
  /** The user's own share here. Missing in reports from before it was shown */
  own_share?: OwnShare;
  external_splits: ExternalSplitInfo[];
  /** Provider that owns the external expense (e.g. "splitwise", "splitpro") */
  provider_type?: SplitProviderType;
  /** The user chose to leave this difference as it is */
  ignored?: boolean;
}

/** A local transaction missing on the external provider */
export interface MissingOnExternal {
  transaction_id: string;
  transaction_title: string;
  transaction_date: string;
  amount: string;
  splits: LocalSplitInfo[];
  /** The provider it is missing on, when the transaction is split across several */
  provider_type?: SplitProviderType;
  /** The user chose to leave this difference as it is */
  ignored?: boolean;
}

/** An external expense missing in local data */
export interface MissingOnLocal {
  external_expense_id: string;
  description: string;
  cost: string;
  currency_code: string;
  date: string;
  users: ExternalSplitInfo[];
  /** Which of the users is the user. Missing in reports from before it was named */
  own_external_user_id?: string;
  unmapped_users?: UnmappedUser[];
  /** Provider that owns the external expense (e.g. "splitwise", "splitpro") */
  provider_type?: SplitProviderType;
  /** The user chose to leave this difference as it is */
  ignored?: boolean;
}

/** What a person paid and owes here, in the same terms as on the provider */
export interface LocalSplitInfo {
  person_name: string;
  external_user_id: string;
  owed_share: string;
  /** Missing in reports from before the direction was compared */
  paid_share?: string;
}

/** What the user paid and owes here, under their id on the provider */
export interface OwnShare {
  external_user_id: string;
  owed_share: string;
  paid_share: string;
}

/** External split share info */
export interface ExternalSplitInfo {
  external_user_id: string;
  first_name: string;
  last_name: string;
  owed_share: string;
  paid_share: string;
}

/** An external user that has no local person mapping */
export interface UnmappedUser {
  external_user_id: string;
  first_name: string;
  last_name: string;
}
