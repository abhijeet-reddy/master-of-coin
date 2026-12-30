import { CirclePlus, Link2, MoreHorizontal, Pencil, Trash2, Unlink } from 'lucide-react';
import type { ProviderGroup, SplitGroup } from '@/api/types';
import { Badge, ControlSize, IconButton, Menu, MenuItem, MenuSeparator, Tone } from '@/ui';
import { activeProviders, providerLabel } from '@/features/people/lib/splitLink';
import { useSplitGroupDialogs } from '../hooks/splitGroupDialogs';
import { useCreateProviderGroup, useUnmapSplitGroup } from '../hooks/useSplitGroupMutations';
import { useSplitProviders } from '../hooks/useSplitGroupQueries';
import { driftBlocksSync, groupDrift, type GroupDrift } from '../lib/groupDrift';
import {
  createBlocked,
  memberSummary,
  providerForGroups,
  unmappedMembers,
  waysLabel,
  wouldBlockSync,
} from '../lib/splitGroupModel';
import styles from './SplitGroups.module.css';

interface Props {
  group: SplitGroup;
  /** The groups on the provider it is linked to, once known. */
  remote?: readonly ProviderGroup[];
}

/** One group: who is in it, how many ways it splits, and where it files. */
export function SplitGroupRow({ group, remote }: Props) {
  const dialogs = useSplitGroupDialogs();
  const unmap = useUnmapSplitGroup(group);
  const create = useCreateProviderGroup(group);
  const providers = useSplitProviders();
  // With no provider connected nothing syncs, so an unlinked member is not a problem.
  const syncs = !!group.config || (providers.data?.length ?? 0) > 0;
  // Where it can still be created: nowhere once it is linked.
  const target = group.config
    ? undefined
    : providerForGroups(activeProviders(providers.data ?? []));
  const drift = groupDrift(group, remote);
  const provider = group.config ? providerLabel(group.config.provider_type) : '';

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
        {syncs && wouldBlockSync(group) ? (
          <Badge tone={Tone.Crit}>{unmappedMembers(group).length} unlinked</Badge>
        ) : driftBlocksSync(drift) ? (
          <Badge tone={Tone.Crit}>Will not sync</Badge>
        ) : group.config ? (
          <Badge tone={Tone.Pos}>{provider}</Badge>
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
          {target ? (
            <MenuItem
              icon={<CirclePlus aria-hidden />}
              onSelect={() => create.mutate(target)}
              disabled={create.isPending}
              blocked={createBlocked(group, target)}
            >
              Create on {providerLabel(target.provider_type)}
            </MenuItem>
          ) : null}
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
      {drift ? <Drift drift={drift} provider={provider} /> : null}
    </li>
  );
}

function Drift({ drift, provider }: { drift: GroupDrift; provider: string }) {
  const { gone, otherName, onlyHere, onlyThere } = drift;
  const lines = [
    gone && `Its ${provider} group is gone, or you are no longer in it. Link it to another one.`,
    otherName && `Called “${otherName}” on ${provider}`,
    onlyHere.length > 0 && `Not in the ${provider} group: ${onlyHere.join(', ')}`,
    onlyThere.length > 0 && `Only in the ${provider} group: ${onlyThere.join(', ')}`,
  ].filter((line): line is string => !!line);
  if (lines.length === 0) return null;
  return (
    <ul className={styles.drift}>
      {lines.map((line) => (
        <li key={line}>{line}</li>
      ))}
    </ul>
  );
}
