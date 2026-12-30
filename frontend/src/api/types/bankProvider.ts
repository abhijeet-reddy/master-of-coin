// Bank provider types matching backend DTOs
import type { ConvertToTransferRequest } from './models';
import type { BankMatchCandidate } from './statementImport';

/** Supported bank provider types */
export enum BankProviderType {
  TRUELAYER = 'TRUELAYER',
}

/** Bank provider record (from GET /bank-providers) */
export interface BankProvider {
  id: string;
  user_id: string;
  account_id: string;
  provider_type: BankProviderType;
  external_account_id: string | null;
  is_active: boolean;
  last_sync_at: string | null;
  created_at: string;
  updated_at: string;
  /** Set when the user disconnected; null while connected or when consent expired. */
  disconnected_at: string | null;
  /** When the bank's consent lapses; null when not known. */
  consent_expires_at: string | null;
  /** Still connected, but the consent lapses within days: ask the user to reconnect. */
  reconnect_due: boolean;
}

/** Response for GET /bank-providers/truelayer/auth-url */
export interface BankAuthUrlResponse {
  auth_url: string;
  state: string;
}

/** Request for POST /bank-providers/:id/sync */
export interface BankSyncRequest {
  from_date?: string;
  to_date?: string;
}

/** Response for POST /bank-providers/:id/sync (202 Accepted) */
export interface StartBankSyncResponse {
  job_id: string;
  status: string;
  message: string;
}

/** A single transaction fetched from the bank provider */
export interface FetchedBankTransaction {
  external_id: string;
  description: string;
  amount: string;
  currency: string;
  date: string;
  transaction_type: string;
  merchant_name: string | null;
  category: string | null;
  already_imported: boolean;
}

/** Balance information from the bank provider */
export interface BankBalanceInfo {
  current: string;
  available: string | null;
  currency: string;
  updated_at: string;
}

/** Summary counts for the sync report */
export interface BankSyncSummary {
  total_fetched: number;
  already_imported: number;
  new_transactions: number;
}

/** The full bank sync report stored in job result */
export interface BankSyncReport {
  provider_type: BankProviderType;
  account_name: string;
  bank_provider_id: string;
  /** The local account ID linked to this bank provider */
  account_id: string;
  balance: BankBalanceInfo | null;
  transactions: FetchedBankTransaction[];
  summary: BankSyncSummary;
}

/** Response for GET /bank-providers/sync/:job_id */
export interface BankSyncJobResponse {
  job_id: string;
  status: string;
  created_at: string;
  started_at?: string;
  completed_at?: string;
  result?: BankSyncReport;
  error?: string;
}

/** Response for GET /bank-providers/sync/:job_id/matches: only rows with a candidate. */
export interface BankMatchesResponse {
  matches: Array<{ external_id: string; candidates: BankMatchCandidate[] }>;
}

/** Request for POST /bank-providers/sync/:job_id/imports: the reviewed rows of that sync */
export interface BankImportRequest {
  transactions: Array<{
    external_transaction_id: string;
    title: string;
    amount: number;
    date: string;
    category_id?: string;
    notes?: string;
    /** Makes the row one side of a transfer; same fields as convert-to-transfer. */
    transfer?: ConvertToTransferRequest;
    /** Shares are magnitudes; the server signs them. Same rules as on POST /transactions. */
    splits?: Array<{ person_id: string; amount: number }>;
    split_group_id?: string;
  }>;
  /** Bank rows to attach to transactions that already exist; nothing is created for these. */
  links: Array<{ external_transaction_id: string; transaction_id: string }>;
}

/** Response of the routes that queue an import (202 Accepted) */
export interface StartBankImportResponse {
  job_id: string;
  status: string;
  total_items: number;
}

/** `skipped` means the row was already imported before. */
export type BankImportStatus = 'created' | 'linked' | 'skipped' | 'failed';

export interface BankImportItem {
  external_transaction_id: string;
  status: BankImportStatus;
  title?: string;
  amount?: string;
  date?: string;
  /** The transaction created or linked. */
  transaction_id?: string;
  error?: string;
  /** The row was imported, but its split did not reach the split provider. */
  sync_error?: string;
}

export interface BankImportSummary {
  total: number;
  processed: number;
  created: number;
  /** How many of the created rows are one side of a transfer. */
  transfers: number;
  linked: number;
  skipped: number;
  failed: number;
}

/** The result of a BANK_IMPORT job. Partial while the job runs, and when it failed. */
export interface BankImportReport {
  summary: BankImportSummary;
  items: BankImportItem[];
}

/** Response for GET /bank-providers/:id/balance */
export interface BankBalanceResponse {
  current: string;
  available: string | null;
  currency: string;
  updated_at: string;
}

/** External bank account from provider (for linking) */
export interface ExternalBankAccount {
  account_id: string;
  account_name: string;
  account_type: string;
  currency: string;
  account_number: string | null;
  sort_code: string | null;
}

/** Request for PUT /bank-providers/:id/link-account */
export interface LinkExternalAccountRequest {
  external_account_id: string;
}
