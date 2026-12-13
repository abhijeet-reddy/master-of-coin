import type { SplitGroup } from '@/api/types';
import { ConfirmDialog } from '@/ui';
import { useDeleteSplitGroup } from '../hooks/useSplitGroupMutations';
import styles from './SplitGroups.module.css';

interface Props {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  group: SplitGroup;
  onDeleted?: () => void;
}

export function DeleteSplitGroupDialog({ open, onOpenChange, group, onDeleted }: Props) {
  const del = useDeleteSplitGroup();
  const used = group.transaction_count;
  return (
    <ConfirmDialog
      open={open}
      onOpenChange={onOpenChange}
      title={`Delete ${group.name}?`}
      confirmLabel="Delete group"
      onConfirm={async () => {
        await del.mutateAsync(group);
        onDeleted?.();
      }}
    >
      <p className={styles.hint}>
        {used
          ? `${used} ${used === 1 ? 'transaction uses' : 'transactions use'} this group. They keep their splits and simply lose the group label; nothing is removed from your ledger.`
          : 'The group and its provider link go. Your people and transactions are untouched.'}
      </p>
    </ConfirmDialog>
  );
}
