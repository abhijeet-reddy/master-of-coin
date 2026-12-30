import {
  SplitProviderType,
  type ProviderGroup,
  type SplitGroup,
  type SplitGroupMember,
  type SplitProvider,
} from '@/api/types';
import type { SelectOption } from '@/ui';
import { providerLabel } from '@/features/people/lib/splitLink';

/** Whether a provider has groups to link, import or compare. The server refuses the others. */
export const listsGroups = (type: SplitProviderType) => type === SplitProviderType.SPLITWISE;

/** The connected provider a group is created on: the first that has groups, else any. */
export const providerForGroups = (providers: readonly SplitProvider[]) =>
  providers.find((p) => listsGroups(p.provider_type)) ?? providers[0];

/** Why a group can't be created on a provider yet, or `null` when it can. */
export function createBlocked(group: SplitGroup, provider: SplitProvider): string | null {
  const label = providerLabel(provider.provider_type);
  if (!listsGroups(provider.provider_type)) return `Not supported for ${label}.`;
  if (group.members.length === 0) return 'Add someone to the group first.';
  const unlinked = group.members.filter((m) => m.split_provider_id !== provider.id);
  if (unlinked.length === 0) return null;
  return `Link to ${label} first: ${unlinked.map((m) => m.person_name).join(', ')}`;
}

/** How many ways this group splits: members plus the owner. */
export function splitWays(group: Pick<SplitGroup, 'split_ways'>): number {
  return group.split_ways;
}

/**
 * Members whose split row the sync refuses.
 *
 * In a linked group: members not mapped to the group's provider. In an unlinked group:
 * members mapped to no provider at all. An unlinked group pushes ungrouped, exactly as a
 * free-form split does, but since #106 the backend refuses any split that names a person
 * with no mapping, whatever the group's own mapping is.
 */
export function unmappedMembers(group: SplitGroup): SplitGroupMember[] {
  return group.members.filter((m) => !m.has_provider_mapping);
}

/** Whether a split across this whole group would not sync, linked group or not. */
export function wouldBlockSync(group: SplitGroup): boolean {
  return unmappedMembers(group).length > 0;
}

/** "1 way" / "3 ways". A memberless group splits 1 way (just the owner): #123, #129. */
export const waysLabel = (n: number): string => `${n} way${n === 1 ? '' : 's'}`;

/** "1 member" / "3 members" (#129). */
export const membersLabel = (n: number): string => `${n} member${n === 1 ? '' : 's'}`;

export function groupOptions(groups: readonly SplitGroup[] | undefined): SelectOption[] {
  return [...(groups ?? [])]
    .sort((a, b) => a.name.localeCompare(b.name))
    .map((g) => ({
      value: g.id,
      label: g.name,
      hint: waysLabel(g.split_ways),
    }));
}

export function providerGroupOptions(groups: readonly ProviderGroup[] | undefined): SelectOption[] {
  return [...(groups ?? [])]
    .sort((a, b) => a.name.localeCompare(b.name))
    .map((g) => ({
      value: g.external_group_id,
      label: g.name,
      hint: membersLabel(g.members.length),
    }));
}

/** A short "Alex, Sam and 2 others" summary for a list row. */
export function memberSummary(group: SplitGroup): string {
  const names = group.members.map((m) => m.person_name);
  if (names.length === 0) return 'Just you';
  if (names.length === 1) return `You and ${names[0]}`;
  if (names.length === 2) return `You, ${names[0]} and ${names[1]}`;
  return `You, ${names[0]}, ${names[1]} and ${names.length - 2} more`;
}
