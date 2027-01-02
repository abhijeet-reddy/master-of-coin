/** Statement import API service */

import { apiClient as api } from './client';
import { PREVIEW_TIMEOUT } from './bulkSync';
import { CONFIRMED, EXTERNAL_WRITES_HEADER } from './externalWrites';
import type {
  BulkCreateRequest,
  BulkCreateResponse,
  CsvLayout,
  ParseResponse,
  Statement,
  StatementAnswer,
  StatementBank,
} from './types';

/** Longer than the server waits for its turn and then for the reader. */
const READ_TIMEOUT = 45_000;
/** Reading saves nothing, so there is nothing to ask about. Asking would read the file twice. */
const NOTHING_WRITTEN = { [EXTERNAL_WRITES_HEADER]: CONFIRMED };

/**
 * Parse CSV file and return transactions for preview
 * @param file - CSV file to parse
 * @param accountId - Target account ID
 * @returns Parsed transactions with duplicate detection
 */
export const parseCSV = async (file: File, accountId: string): Promise<ParseResponse> => {
  const formData = new FormData();
  formData.append('file', file);
  formData.append('account_id', accountId);

  const response = await api.post<ParseResponse>('/transactions/import/parse', formData, {
    headers: {
      'Content-Type': 'multipart/form-data',
    },
  });

  return response.data;
};

export interface ReadOptions {
  /** Opens a locked file. Sent with this one request and not kept. */
  password?: string;
  /** Read it as this bank's statement instead of recognising it. */
  bank?: StatementBank;
  signal?: AbortSignal;
}

/** Read a PDF statement. A locked or unknown file is an answer, not an error. */
export const readStatement = async (
  file: File,
  { password, bank, signal }: ReadOptions = {}
): Promise<StatementAnswer> => {
  const form = new FormData();
  form.append('file', file);
  if (password) form.append('password', password);
  if (bank) form.append('bank', bank);
  const response = await api.post<StatementAnswer>('/transactions/import/statement', form, {
    headers: { 'Content-Type': 'multipart/form-data', ...NOTHING_WRITTEN },
    timeout: READ_TIMEOUT,
    signal,
  });
  return response.data;
};

/** The rows of a file as rows to review, with those that look like duplicates marked. */
export const checkStatementRows = async (
  { currency, rows }: Pick<Statement, 'currency' | 'rows'>,
  accountId: string
): Promise<ParseResponse> => {
  const response = await api.post<ParseResponse>(
    '/transactions/import/check',
    { account_id: accountId, currency, rows },
    { headers: NOTHING_WRITTEN }
  );
  return response.data;
};

/** The columns of bank files the user has matched, newest first. */
export const getCsvLayouts = async (): Promise<CsvLayout[]> =>
  (await api.get<CsvLayout[]>('/transactions/import/layouts')).data;

/** Remember the columns of one kind of file, in place of what was chosen for it before. */
export const saveCsvLayout = async (layout: CsvLayout): Promise<void> => {
  await api.put('/transactions/import/layouts', layout, { headers: NOTHING_WRITTEN });
};

/**
 * Bulk create transactions
 * @param request - Bulk create request with account_id and transactions
 * @returns Created/failed counts and transaction responses
 */
export const bulkCreateTransactions = async (
  request: BulkCreateRequest
): Promise<BulkCreateResponse> => {
  const response = await api.post<BulkCreateResponse>('/transactions/bulk-create', request, {
    timeout: PREVIEW_TIMEOUT,
  });
  return response.data;
};
