import { RotateCcw, Trash2 } from 'lucide-react';
import type { Account, Transaction } from '@/api/types';
import { DateStyle } from '@/lib/format';
import { usePreferences } from '@/lib/preferences';
import { txAccountName } from '@/lib/txAccountName';
import { txCurrency } from '@/lib/txCurrency';
import { Button, Checkbox, ControlSize, IconButton, Money, SignDisplay } from '@/ui';
import { daysLeft, isSoon, purgeLabel } from '../lib/trashModel';
import { RemainingExpense } from './RemainingExpense';
import styles from './Trash.module.css';

interface Props {
  tx: Transaction;
  account?: Pick<Account, 'name' | 'currency'>;
  category: string | null;
  selected: boolean;
  onToggle: (on: boolean) => void;
  restoring: boolean;
  onRestore: () => void;
  onDelete: () => void;
}

/** One deleted transaction: what it was, when it goes for good, and the two ways out. */
export function TrashRow({
  tx,
  account,
  category,
  selected,
  onToggle,
  restoring,
  onRestore,
  onDelete,
}: Props) {
  const { savedCurrency, fmt } = usePreferences();
  const days = daysLeft(tx);
  return (
    <li className={styles.row} data-selected={selected} aria-label={tx.title}>
      <Checkbox checked={selected} onCheckedChange={onToggle} aria-label={`Select ${tx.title}`} />
      <div className={styles.main}>
        <p className={styles.title}>{tx.title}</p>
        <p className={styles.meta}>
          <span>{fmt.date(tx.date, DateStyle.Medium)}</span>
          <span>{txAccountName(tx, account)}</span>
          {tx.payment ? <span>Payment</span> : category ? <span>{category}</span> : null}
          {tx.transfer_info ? <span>Transfer</span> : null}
        </p>
      </div>
      <span className={styles.amount}>
        <Money
          amount={tx.amount}
          currency={txCurrency(tx, () => account?.currency) ?? savedCurrency}
          sign={SignDisplay.Always}
        />
      </span>
      <span className={styles.when}>
        <span>Deleted {tx.deleted_at ? fmt.date(tx.deleted_at, DateStyle.Medium) : ''}</span>
        <span className={isSoon(days) ? styles.soon : undefined}>{purgeLabel(days)}</span>
      </span>
      <span className={styles.actions}>
        <Button
          size={ControlSize.Sm}
          icon={<RotateCcw aria-hidden />}
          loading={restoring}
          onClick={onRestore}
        >
          Restore
        </Button>
        <IconButton
          size={ControlSize.Sm}
          label={`Delete ${tx.title} forever`}
          icon={<Trash2 aria-hidden />}
          onClick={onDelete}
        />
      </span>
      {tx.remaining_expenses?.length ? (
        <div className={styles.remainingList}>
          {tx.remaining_expenses.map((expense) => (
            <RemainingExpense key={expense.id} tx={tx} expense={expense} />
          ))}
        </div>
      ) : null}
    </li>
  );
}
