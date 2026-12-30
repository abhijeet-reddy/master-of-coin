import { useMutation, useQueryClient } from '@tanstack/react-query';
import { Check, RefreshCw, TriangleAlert } from 'lucide-react';
import { keys } from '@/api/keys';
import { retrySync } from '@/api/splitSync';
import { toastFailure } from '@/lib/toastFailure';
import { Badge, IconButton, Tone, toast } from '@/ui';
import { useSplitSyncStatus } from '../hooks/useTxQueries';
import styles from './Transactions.module.css';

/**
 * Provider sync state for one split: not synced, synced (links out), syncing, or failed with retry.
 * Always says something, so nobody in a split is left without a tag (#69).
 */
export function SplitSyncBadge({ splitId }: { splitId: string }) {
  const qc = useQueryClient();
  const status = useSplitSyncStatus(splitId);
  const retry = useMutation({
    mutationFn: retrySync,
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: keys.splitSyncStatus(splitId) });
      toast.success('Retry queued', { description: 'The sync will run again shortly.' });
    },
    onError: (e) => toastFailure('Retry failed', e, 'Could not retry the sync. Try again later.'),
  });
  if (status.isLoading) return <Badge>Checking</Badge>;
  const rec = status.data?.[0];
  // A lookup that failed is not proof that the person is not synced.
  if (!rec && status.isError) return <Badge tone={Tone.Warn}>Sync unknown</Badge>;
  // `deleted`: the expense was removed from the provider, e.g. the transaction is in Trash.
  if (!rec || rec.sync_status === 'deleted') return <Badge>Not synced</Badge>;
  if (rec.sync_status === 'synced')
    return rec.external_url ? (
      <a
        className={styles.syncLink}
        href={rec.external_url}
        target="_blank"
        rel="noopener noreferrer"
      >
        <Badge tone={Tone.Pos} icon={<Check aria-hidden />}>
          Synced
        </Badge>
      </a>
    ) : (
      <Badge tone={Tone.Pos} icon={<Check aria-hidden />}>
        Synced
      </Badge>
    );
  if (rec.sync_status === 'pending') return <Badge tone={Tone.Warn}>Syncing...</Badge>;
  return (
    <span className={styles.syncFail} title={rec.last_error || 'Sync failed'}>
      <Badge tone={Tone.Crit} icon={<TriangleAlert aria-hidden />}>
        Failed
      </Badge>
      <IconButton
        label="Retry sync"
        icon={<RefreshCw />}
        onClick={() => retry.mutate(rec.id)}
        disabled={retry.isPending}
      />
    </span>
  );
}
