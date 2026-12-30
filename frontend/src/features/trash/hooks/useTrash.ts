/** The trash list and the writes it adds; restore comes from the ledger. */
import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { toApiError } from '@/api/client';
import { keys } from '@/api/keys';
import { retrySync } from '@/api/splitSync';
import { getTrashTransactions, permanentDeleteTransaction } from '@/api/transactions';
import type { SplitSyncStatus, Transaction } from '@/api/types';
import { providerLabel } from '@/features/people/lib/splitLink';
import { invalidateAfterWrite } from '@/features/transactions/hooks/useTxMutations';
import { toast } from '@/ui';
import { pageParams } from '../lib/trashModel';

export function useTrash(page: number) {
  const params = pageParams(page);
  return useQuery({
    queryKey: [...keys.transactions.trash, params],
    queryFn: () => getTrashTransactions(params),
    placeholderData: keepPreviousData,
  });
}

/** Delete a trashed transaction's expense on its provider again, or look for it again. */
export function useRetryRemoteDelete() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (expense: SplitSyncStatus) => retrySync(expense.id),
    onSuccess: (record) => {
      const provider = providerLabel(record.provider_type);
      if (record.sync_status === 'deleted') toast.success(`No longer on ${provider}`);
      else toast.info(`May still be on ${provider}`, { description: 'Nothing was deleted.' });
    },
    onError: (e) => toast.error('Retry failed', { description: toApiError(e).message }),
    // Awaited, so the button stays busy until the row shows the outcome.
    onSettled: () =>
      Promise.all([
        qc.invalidateQueries({ queryKey: keys.transactions.trash }),
        qc.invalidateQueries({ queryKey: keys.splitSync }),
      ]),
  });
}

export function useDeleteForever() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (tx: Pick<Transaction, 'id' | 'title'>) => permanentDeleteTransaction(tx.id),
    onSuccess: (_v, tx) => {
      invalidateAfterWrite(qc);
      toast.success('Deleted forever', { description: tx.title });
    },
  });
}
