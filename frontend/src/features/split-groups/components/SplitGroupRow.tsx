import { Link2, MoreHorizontal, Pencil, Trash2, Unlink } from 'lucide-react';
import type { SplitGroup } from '@/api/types';
import { Badge, ControlSize, IconButton, Menu, MenuItem, MenuSeparator, Tone } from '@/ui';
import { providerLabel } from '@/features/people/lib/splitLink';
import { useSplitGroupDialogs } from '../hooks/splitGroupDialogs';
import { useUnmapSplitGroup } from '../hooks/useSplitGroupMutations';
import { memberSummary, unmappedMembers, waysLabel } from '../lib/splitGroupModel';
import styles from './SplitGroups.module.css';

/** One group: who is in it, how many ways it splits, and where it files. */
export function SplitGroupRow({ group }: { group: SplitGroup }) {
  const dialogs = useSplitGroupDialogs();
  const unmap = useUnmapSplitGroup(group);
  const blocked = unmappedMembers(group);

  return (
    <li className={styles.row} aria-labelledby={`split-group-${group.id}`}>
      <div className={styles.rowMain}>
        <span id={`split-group-${group.id}`} className={styles.name}>
          {group.name}
        </span>
        <span className={styles.meta}>
          {memberSummary(group)} &middot; splits {waysLabel(group.split_ways)}
          {group.transaction_count > 0
            ? ` · ${group.transaction_count} transaction${group.transaction_count === 1 ? '' : 's'}`
            : ''}
        </span>
      </div>
      <div className={styles.rowActions}>
        {group.config ? (
          <Badge tone={blocked.length > 0 ? Tone.Crit : Tone.Pos}>
            {blocked.length > 0
              ? `${blocked.length} unlinked`
              : providerLabel(group.config.provider_type)}
          </Badge>
        ) : (
          <Badge tone={Tone.Neutral}>Not linked</Badge>
        )}
        <Menu
          label={`Actions for ${group.name}`}
          trigger={
            <IconButton
              label={`Actions for ${group.name}`}
              icon={<MoreHorizontal />}
              size={ControlSize.Sm}
            />
          }
        >
          <MenuItem icon={<Pencil aria-hidden />} onSelect={() => dialogs.openEdit(group)}>
            Edit
          </MenuItem>
          <MenuItem icon={<Link2 aria-hidden />} onSelect={() => dialogs.openLink(group)}>
            {group.config ? 'Change provider group' : 'Link to a provider group'}
          </MenuItem>
          {group.config ? (
            <MenuItem icon={<Unlink aria-hidden />} onSelect={() => void unmap.mutateAsync()}>
              Unlink provider group
            </MenuItem>
          ) : null}
          <MenuSeparator />
          <MenuItem
            icon={<Trash2 aria-hidden />}
            danger
            onSelect={() => dialogs.confirmDelete(group)}
          >
            Delete
          </MenuItem>
        </Menu>
      </div>
    </li>
  );
}
