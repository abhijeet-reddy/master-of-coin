import type { ProviderGroup, SplitGroup, SplitGroupMember } from '@/api/types';
import type { SelectOption } from '@/ui';

/** How many ways this group splits: members plus the owner. */
export function splitWays(group: Pick<SplitGroup, 'split_ways'>): number {
  return group.split_ways;
}

/**
 * Members who cannot be pushed to the group's mapped provider.
 *
 * Empty when the group has no provider mapping at all, and that is correct rather than
 * optimistic: an unmapped group pushes ungrouped, exactly as a free-form split does,
 * so nothing is refused. The warning only applies to a group that IS mapped, where an
 * unmapped member genuinely blocks the sync.
 */
export function unmappedMembers(group: SplitGroup): SplitGroupMember[] {
  if (!group.config) return [];
  return group.members.filter((m) => !m.has_provider_mapping);
}

/**
 * Whether picking this group would currently produce a refused sync.
 *
 * False for an unmapped group, because an unmapped group does not refuse.
 */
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
