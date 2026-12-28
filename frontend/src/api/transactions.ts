import { ApiError, ApiErrorKind, apiClient } from './client';
import type {
  Transaction,
  CreateTransactionRequest,
  CreateDebtTransactionRequest,
  UpdateTransactionRequest,
  UpdateExpenseDetailsRequest,
  PaginatedResponse,
  QueryParams,
} from './types';

/**
 * Get transactions with optional filters
 */
export async function getTransactions(
  params?: QueryParams
): Promise<PaginatedResponse<Transaction>> {
  const limit = params?.limit || 50;
  const offset = params?.offset || 0;

  const response = await apiClient.get<Transaction[]>('/transactions', {
    params: {
      ...params,
      limit,
      offset,
    },
  });

  // Backend returns a simple array directly (not wrapped in ApiResponse)
  const transactions = response.data;

  // The real total is X-Total-Count (exposed via CORS). Never guess it from the
  // page length: that shows the page size as the total and offers an empty next
  // page whenever the match count is an exact multiple of the page size (#88).
  const total = readTotalCount(response.headers['x-total-count']);

  return {
    data: transactions,
    pagination: {
      total,
      limit,
      offset,
      has_more: offset + transactions.length < total,
    },
  };
}

/** The server's page cap: a larger `limit` is refused. */
export const MAX_PAGE_SIZE = 1000;
const MAX_READS = 3;

/**
 * Every transaction matching the filters, newest first, however many pages that takes. For
 * figures summed from rows, where one page would quietly give a partial total (#160).
 * Pages are read by offset, so a row added or removed part way shifts them; the read then
 * starts again, and rejects rather than return a set that does not match the server's total.
 */
export async function getAllTransactions(
  filters: Omit<QueryParams, 'limit' | 'offset'> = {}
): Promise<Transaction[]> {
  for (let read = 0; read < MAX_READS; read++) {
    const page = (offset: number) => getTransactions({ ...filters, limit: MAX_PAGE_SIZE, offset });
    const first = await page(0);
    const { total } = first.pagination;
    const offsets: number[] = [];
    for (let at = MAX_PAGE_SIZE; at < total; at += MAX_PAGE_SIZE) offsets.push(at);
    const pages = [first, ...(await Promise.all(offsets.map(page)))];
    const byId = new Map(pages.flatMap((p) => p.data).map((t) => [t.id, t]));
    if (byId.size === total && pages.every((p) => p.pagination.total === total))
      return [...byId.values()];
  }
  throw new ApiError(
    ApiErrorKind.Server,
    'Transactions kept changing while they were loading. Try again.',
    null
  );
}

/** The X-Total-Count header as a non-negative integer; rejects when absent or malformed. */
export function readTotalCount(raw: unknown): number {
  const text = typeof raw === 'string' ? raw.trim() : '';
  if (!/^\d+$/.test(text)) {
    throw new ApiError(
      ApiErrorKind.Server,
      'The server did not report how many transactions match. Try again.',
      null
    );
  }
  return Number(text);
}

/**
 * Get a single transaction by ID
 */
export async function getTransaction(id: string): Promise<Transaction> {
  const response = await apiClient.get<Transaction>(`/transactions/${id}`);
  return response.data;
}

/**
 * Create a new transaction. Pass the same `idempotencyKey` when resending the same
 * create, so a retry after a timeout cannot store it twice (#124).
 */
export async function createTransaction(
  data: CreateTransactionRequest,
  idempotencyKey?: string
): Promise<Transaction> {
  const response = await apiClient.post<Transaction>('/transactions', data, {
    headers: idempotencyKey ? { 'Idempotency-Key': idempotencyKey } : undefined,
  });
  return response.data;
}

/**
 * Update an existing transaction
 */
export async function updateTransaction(
  id: string,
  data: UpdateTransactionRequest
): Promise<Transaction> {
  const response = await apiClient.put<Transaction>(`/transactions/${id}`, data);
  return response.data;
}

/**
 * Delete a transaction
 */
export async function deleteTransaction(id: string): Promise<void> {
  await apiClient.delete(`/transactions/${id}`);
}

/**
 * Create a "paid by others" (debt) transaction
 */
export async function createDebtTransaction(
  data: CreateDebtTransactionRequest
): Promise<Transaction> {
  const response = await apiClient.post<Transaction>('/debt-transactions', data);
  return response.data;
}

/**
 * Update expense details (total_cost, expense_participants) on a debt transaction
 */
export async function updateDebtExpenseDetails(
  transactionId: string,
  data: UpdateExpenseDetailsRequest
): Promise<Transaction> {
  const response = await apiClient.put<Transaction>(
    `/debt-transactions/${transactionId}/metadata`,
    data
  );
  return response.data;
}

/** Soft-deleted (trashed) transactions, with the server total from X-Total-Count. */
export async function getTrashTransactions(
  params?: Pick<QueryParams, 'limit' | 'offset'>
): Promise<PaginatedResponse<Transaction>> {
  return getTransactions({ ...params, is_deleted: true });
}

/**
 * Restore a soft-deleted transaction
 */
export async function restoreTransaction(id: string): Promise<Transaction> {
  const response = await apiClient.post<Transaction>(`/transactions/${id}/restore`);
  return response.data;
}

/**
 * Permanently delete a soft-deleted transaction (cannot be undone)
 */
export async function permanentDeleteTransaction(id: string): Promise<void> {
  await apiClient.delete(`/transactions/${id}`, {
    params: { is_permanent: true },
  });
}

export interface BulkDeleteResult {
  deleted: number;
  failed: { id: string; error: string }[];
}

/** Soft delete up to 500 transactions in one call. */
export async function bulkDeleteTransactions(ids: string[]): Promise<BulkDeleteResult> {
  const response = await apiClient.post<BulkDeleteResult>('/transactions/bulk-delete', { ids });
  return response.data;
}
