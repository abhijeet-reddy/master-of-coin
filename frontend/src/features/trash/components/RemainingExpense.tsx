import { ExternalLink, RefreshCw, TriangleAlert } from 'lucide-react';
import type { SplitSyncStatus, Transaction } from '@/api/types';
import { providerLabel } from '@/features/people/lib/splitLink';
import { Badge, Button, ButtonVariant, buttonClass, ControlSize, Tone } from '@/ui';
import { useRetryRemoteDelete } from '../hooks/useTrash';
import styles from './Trash.module.css';

interface Props {
  tx: Pick<Transaction, 'title'>;
  expense: SplitSyncStatus;
}

/**
 * An expense the split provider still has although its transaction is in the trash (#262).
 * Without an expense id MOC only knows that one may be there, so it says no more than that.
 */
export function RemainingExpense({ tx, expense }: Props) {
  const retry = useRetryRemoteDelete();
  const provider = providerLabel(expense.provider_type);
  const known = Boolean(expense.external_expense_id);
  const action = known ? 'Try again' : 'Check again';
  return (
    <div className={styles.remaining}>
      <Badge tone={Tone.Warn} icon={<TriangleAlert aria-hidden />}>
        {known ? `Still on ${provider}` : `May still be on ${provider}`}
      </Badge>
      <p className={styles.reason}>{expense.last_error || 'The delete has not finished yet.'}</p>
      <span className={styles.remainingActions}>
        {expense.external_url ? (
          <a
            className={buttonClass(ButtonVariant.Ghost, ControlSize.Sm)}
            href={expense.external_url}
            target="_blank"
            rel="noopener noreferrer"
          >
            <ExternalLink aria-hidden />
            Open on {provider}
          </a>
        ) : null}
        <Button
          size={ControlSize.Sm}
          icon={<RefreshCw aria-hidden />}
          loading={retry.isPending}
          aria-label={`${action}: ${tx.title} on ${provider}`}
          onClick={() => retry.mutate(expense)}
        >
          {action}
        </Button>
      </span>
    </div>
  );
}
