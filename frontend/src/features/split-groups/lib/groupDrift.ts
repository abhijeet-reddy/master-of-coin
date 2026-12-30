import type { ProviderGroup, SplitGroup } from '@/api/types';

/** How a linked split group and its provider group differ now. */
export interface GroupDrift {
  /** The provider group is gone, or you are no longer in it. */
  gone: boolean;
  /** The provider group's name, when it is another one. */
  otherName: string | null;
  /** In the provider group only. They pay nothing towards a split of this group. */
  onlyThere: string[];
  /** In the split group only. A sync that names them is refused. */
  onlyHere: string[];
}

/** `null` when the group is not linked, or its provider's groups are not known. */
export function groupDrift(
  group: SplitGroup,
  remote: readonly ProviderGroup[] | undefined
): GroupDrift | null {
  if (!group.config || !remote) return null;
  const id = group.config.external_group_id;
  const there = remote.find((g) => g.external_group_id === id);
  if (!there) return { gone: true, otherName: null, onlyThere: [], onlyHere: [] };

  const here = new Set(group.members.map((m) => m.person_id));
  const linkedThere = new Set(there.members.flatMap((m) => m.people.map((p) => p.id)));
  return {
    gone: false,
    otherName: there.name.trim() === group.name.trim() ? null : there.name,
    onlyThere: there.members
      .filter((m) => !m.is_you && !m.people.some((p) => here.has(p.id)))
      .map((m) => m.full_name),
    // Someone without a link is counted by the "unlinked" badge already.
    onlyHere: group.members
      .filter((m) => m.has_provider_mapping && !linkedThere.has(m.person_id))
      .map((m) => m.person_name),
  };
}

/** Whether syncing a split of the whole group would be refused because of the difference. */
export const driftBlocksSync = (drift: GroupDrift | null) =>
  !!drift && (drift.gone || drift.onlyHere.length > 0);
