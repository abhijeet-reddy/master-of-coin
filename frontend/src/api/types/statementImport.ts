/** Statement import types */
import type { ConvertToTransferRequest, TransferInfo } from './models';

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

/** Bank sync metadata to link imported transactions to their external bank IDs */
export interface BankSyncMetadata {
  bank_provider_id: string;
  external_transaction_ids: string[];
  /** Bank rows to attach to transactions that already exist; nothing is created for these. */
  links?: Array<{ external_transaction_id: string; transaction_id: string }>;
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
  }>;
  /** Optional bank sync metadata for creating bank_sync_records alongside transactions */
  bank_sync_metadata?: BankSyncMetadata;
}

export interface BulkCreateResponse {
  success: boolean;
  data: {
    created: number;
    /** How many of the created rows are one side of a transfer. */
    transfers: number;
    failed: number;
    transactions: unknown[]; // TransactionResponse[]
    errors?: Array<{
      index: number;
      error: string;
    }>;
    linked: number;
    link_errors?: Array<{
      external_transaction_id: string;
      error: string;
    }>;
  };
}
