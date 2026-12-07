import type { ProviderGroup, SplitGroup, SplitGroupMember } from '@/api/types';
import type { SelectOption } from '@/ui';

/** How many ways this group splits: members plus the owner. */
export function splitWays(group: Pick<SplitGroup, 'split_ways'>): number {
  return group.split_ways;
}

/**
 * Members who cannot be pushed to the group's mapped provider.
 *
 * A sync involving the group is REFUSED while this is non-empty, so it is surfaced
 * before the group is picked rather than after a sync fails.
 */
export function unmappedMembers(group: SplitGroup): SplitGroupMember[] {
  if (!group.config) return [];
  return group.members.filter((m) => !m.has_provider_mapping);
}

/** Whether picking this group would currently produce a refused sync. */
export function wouldBlockSync(group: SplitGroup): boolean {
  return unmappedMembers(group).length > 0;
}

export function groupOptions(groups: readonly SplitGroup[] | undefined): SelectOption[] {
  return [...(groups ?? [])]
    .sort((a, b) => a.name.localeCompare(b.name))
    .map((g) => ({
      value: g.id,
      label: g.name,
      hint: `${g.split_ways} ways`,
    }));
}

export function providerGroupOptions(
  groups: readonly ProviderGroup[] | undefined
): SelectOption[] {
  return [...(groups ?? [])]
    .sort((a, b) => a.name.localeCompare(b.name))
    .map((g) => ({
      value: g.external_group_id,
      label: g.name,
      hint: `${g.members.length} members`,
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
