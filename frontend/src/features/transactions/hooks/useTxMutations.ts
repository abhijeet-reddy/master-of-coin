/**
 * Transaction writes. Deletes are soft and come with an Undo toast that
 * restores through POST /transactions/:id/restore.
 */
import { useMutation, useQueryClient, type QueryClient } from '@tanstack/react-query';
import { useCallback, useRef } from 'react';
import { ApiErrorKind, toApiError } from '@/api/client';
import { keyForAttempt, type PendingCreate } from '@/api/idempotency';
import { keys } from '@/api/keys';
import { resolveSplitMismatch, syncTransactionSplit } from '@/api/splitSync';
import {
  bulkDeleteTransactions,
  createDebtTransaction,
  createTransaction,
  deleteTransaction,
  restoreTransaction,
  updateTransaction,
} from '@/api/transactions';
import { convertToTransfer, createTransfer } from '@/api/transfers';
import type {
  ConvertToTransferRequest,
  CreateTransferRequest,
  SplitSyncResult,
  Transaction,
} from '@/api/types';
import { providerLabel } from '@/features/people/lib/splitLink';
import { toastFailure } from '@/lib/toastFailure';
import { toast } from '@/ui';
import type { TxMarkPlan, TxSubmitPlan } from '../forms/transactionForm';

/**
 * Everything a transaction write can change: lists, balances, debts, budgets, net worth and
 * spend, sync tags. Categories, provider links, rates and jobs stay cached.
 */
export function invalidateAfterWrite(qc: QueryClient) {
  for (const key of [
    keys.transactions.all,
    keys.accounts.all,
    keys.analytics.all,
    keys.people.all,
    keys.budgets.all,
    keys.splitSync,
    keys.splitLinks.all,
    keys.bankBalances,
  ]) {
    void qc.invalidateQueries({ queryKey: key });
  }
}

const plural = (n: number, one: string) => `${n} ${one}${n === 1 ? '' : 's'}`;

export function useRestore() {
  const qc = useQueryClient();
  return useCallback(
    async (ids: readonly string[]) => {
      const results = await Promise.allSettled(ids.map((id) => restoreTransaction(id)));
      invalidateAfterWrite(qc);
      const errors = results
        .filter((r) => r.status === 'rejected')
        .map((r) => toApiError(r.reason));
      // Declined in the confirmation: left in Trash on purpose.
      if (errors.some((e) => e.isDeclined)) return;
      const failed = errors.length;
      // A refusal (e.g. the bank row was imported again) says why; anything else points to Trash.
      const refusal = errors.find((e) => e.kind === ApiErrorKind.Conflict);
      if (failed)
        toast.error(`${plural(failed, 'transaction')} could not be restored`, {
          description: refusal?.message ?? 'Find them in Trash.',
        });
      else
        toast.success(
          ids.length === 1
            ? 'Transaction restored'
            : `${plural(ids.length, 'transaction')} restored`
        );
    },
    [qc]
  );
}

/** Delete one; resolves once deleted so a ConfirmDialog can wait on it and show the error inline. */
export function useDeleteTransaction() {
  const qc = useQueryClient();
  const restore = useRestore();
  return useMutation({
    mutationFn: (tx: Pick<Transaction, 'id' | 'title'>) => deleteTransaction(tx.id),
    onSuccess: (_d, tx) => {
      invalidateAfterWrite(qc);
      toast.success('Transaction deleted', {
        description: `${tx.title} moved to Trash.`,
        action: { label: 'Undo', onClick: () => void restore([tx.id]) },
      });
    },
  });
}

export function useBulkDelete() {
  const qc = useQueryClient();
  const restore = useRestore();
  return useMutation({
    mutationFn: (ids: string[]) => bulkDeleteTransactions(ids),
    onSuccess: (res, ids) => {
      invalidateAfterWrite(qc);
      const failed = new Set(res.failed.map((f) => f.id));
      const done = ids.filter((id) => !failed.has(id));
      if (done.length) {
        toast.success(`${plural(done.length, 'transaction')} deleted`, {
          description: 'Moved to Trash.',
          action: { label: 'Undo', onClick: () => void restore(done) },
        });
      }
      if (failed.size) {
        toast.error(`${plural(failed.size, 'transaction')} could not be deleted`, {
          description: res.failed[0]?.error,
        });
      }
    },
  });
}

const SAVED: Record<(TxSubmitPlan | TxMarkPlan)['kind'], string> = {
  create: 'Transaction added',
  createDebt: 'Transaction added',
  update: 'Transaction updated',
  mark: 'Marked as payment',
};

/** Runs a planned create, debt create, update or mark. */
export function useSaveTransaction() {
  const qc = useQueryClient();
  // The key of the last create that did not succeed. Saving the same body again
  // reuses it, so a create that timed out but committed is answered, not duplicated.
  const pendingCreate = useRef<PendingCreate | null>(null);
  return useMutation({
    mutationFn: async (plan: TxSubmitPlan | TxMarkPlan): Promise<Transaction> => {
      if (plan.kind === 'create') {
        const attempt = keyForAttempt(pendingCreate.current, plan.body);
        pendingCreate.current = attempt;
        const tx = await createTransaction(plan.body, attempt.key);
        pendingCreate.current = null;
        return tx;
      }
      if (plan.kind === 'createDebt') return createDebtTransaction(plan.body);
      if (plan.kind === 'mark') return updateTransaction(plan.id, plan.body);
      // One request, so declining what it changes elsewhere keeps none of the edit.
      return updateTransaction(plan.id, { ...plan.body, expense_details: plan.metadata });
    },
    onSuccess: (tx, plan) => {
      invalidateAfterWrite(qc);
      toast.success(SAVED[plan.kind], { description: tx.title });
      const waiting = tx.split_links?.find((l) => l.status === 'waiting');
      if (waiting)
        toast.info(`Not on ${providerLabel(waiting.provider_type)} yet`, {
          description: `${waiting.detail ? `${waiting.detail}. ` : ''}It waits in Links to review.`,
        });
    },
  });
}

export function useCreateTransfer() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (req: CreateTransferRequest) => createTransfer(req),
    onSuccess: () => {
      invalidateAfterWrite(qc);
      toast.success('Transfer created', { description: 'Both accounts are updated.' });
    },
  });
}

export function useConvertToTransfer() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ id, req }: { id: string; req: ConvertToTransferRequest }) =>
      convertToTransfer(id, req),
    onSuccess: (_r, { req }) => {
      invalidateAfterWrite(qc);
      toast.success('Converted to transfer', {
        description: req.counterpart_transaction_id
          ? 'The two transactions are now linked as a transfer.'
          : 'The transaction is now linked as a transfer.',
      });
    },
  });
}

export type MismatchResult = Extract<SplitSyncResult, { status: 'mismatch' }>;

/**
 * Sync a split with the provider. A mismatch is handed back for the user to resolve, and so is
 * a split that nobody has said yet what to do with.
 */
export function useSplitSync(onMismatch: (m: MismatchResult) => void, onNeedsReview: () => void) {
  const qc = useQueryClient();
  const refresh = () => invalidateAfterWrite(qc);
  const sync = useMutation({
    mutationFn: (txId: string) => syncTransactionSplit(txId),
    onSuccess: (res) => {
      if (res.status === 'mismatch') return onMismatch(res);
      refresh();
      if (res.status === 'needs_review') return onNeedsReview();
      if (res.status === 'synced') toast.info('Already in sync');
      else if (res.status === 'linked')
        toast.success('Synced', { description: 'Existing expense found and linked.' });
      else toast.success('Synced', { description: 'New expense created on the split provider.' });
    },
    onError: (e) => toastFailure('Sync failed', e),
  });
  const resolve = useMutation({
    mutationFn: ({
      txId,
      expenseId,
      action,
    }: {
      txId: string;
      expenseId: string;
      action: 'push' | 'pull';
    }) => resolveSplitMismatch(txId, { external_expense_id: expenseId, action }),
    onSuccess: (_r, { action }) => {
      refresh();
      toast.success(action === 'push' ? 'Pushed' : 'Pulled', {
        description:
          action === 'push'
            ? 'Local splits pushed to the split provider.'
            : 'Local splits updated from the split provider.',
      });
    },
  });
  return { sync, resolve };
}
