/** Which people in a split are not synced, and how to say so before the save. */
import type { Person } from '@/api/types';

/**
 * The people in the split with no split provider link at all.
 *
 * The same rule the backend applies at push time (#106): one such row and the whole
 * expense is not synced, whatever the split group's own mapping. A repayment leaves them out
 * and syncs the rest (#363). Blank rows and people still loading are left out, so the warning
 * never names someone it is not sure about.
 */
export function unlinkedPeople(
  personIds: readonly string[],
  people: readonly Person[] | undefined
): Person[] {
  return (people ?? []).filter((p) => !p.split_config && personIds.includes(p.id));
}

const names = new Intl.ListFormat('en', { style: 'long', type: 'conjunction' });

/** `othersSync`: money that came in, split with linked people too. Their parts still sync. */
export function unlinkedWarning(
  people: readonly Pick<Person, 'name'>[],
  othersSync = false
): string {
  const who = names.format(people.map((p) => p.name));
  if (othersSync) {
    return `${who} ${people.length === 1 ? 'is' : 'are'} not linked to a split provider, so their part will save but not sync. The rest of this split still syncs.`;
  }
  return `${who} ${people.length === 1 ? 'is' : 'are'} not linked to a split provider, so this transaction will save but not sync. Link them on the People page, or remove them from this split.`;
}
