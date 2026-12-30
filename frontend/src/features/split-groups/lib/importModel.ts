import {
  ImportAction,
  type ImportMember,
  type ImportSplitGroupRequest,
  type Person,
  type ProviderGroup,
  type ProviderGroupMember,
} from '@/api/types';
import type { SelectOption } from '@/ui';
import { NAME_MAX } from '../forms/splitGroupForm';
import { membersLabel } from './splitGroupModel';

/** A picker value: one of these two, or the id of a person. */
export const NEW_PERSON = 'new';
export const LEAVE_OUT = 'leave-out';

export interface ImportRow {
  member: ProviderGroupMember;
  pick: string;
  /** Nobody chose this person: they only have the same name. */
  guessed: boolean;
}

const plain = (s: string) => s.trim().toLocaleLowerCase();
const cut = (s: string) => [...s].slice(0, NAME_MAX).join('').trim();

/** Everyone in the group except you. */
export const othersIn = (group: ProviderGroup) => group.members.filter((m) => !m.is_you);

/** Groups to import. One that a split group is linked to is shown, but can't be picked. */
export function importableGroups(groups: readonly ProviderGroup[]): SelectOption[] {
  return [...groups]
    .sort((a, b) => a.name.localeCompare(b.name))
    .map((g) => {
      const linked = g.split_groups[0];
      return {
        value: g.external_group_id,
        label: g.name,
        hint: linked ? `Linked to ${linked.name}` : membersLabel(othersIn(g).length + 1),
        disabled: !!linked,
      };
    });
}

/**
 * The person each unlinked member probably is: the only one with that full name, or whose
 * name is just their first name. Anyone who fits two members, or two people who fit one,
 * is not guessed at all.
 */
export function guessPeople(
  members: readonly ProviderGroupMember[],
  people: readonly Person[]
): Map<string, string> {
  const free = people.filter((p) => !p.split_config);
  const found = members
    .filter((m) => m.people.length === 0)
    .map((m) => {
      const full = plain(m.full_name);
      const same = free.filter((p) => plain(p.name) === full);
      const first = free.filter((p) => plain(p.name) === full.split(/\s+/)[0]);
      const fits = same.length > 0 ? same : first;
      return { member: m.external_user_id, person: fits.length === 1 ? fits[0].id : null };
    });
  const guesses = new Map<string, string>();
  for (const { member, person } of found) {
    if (person && found.filter((f) => f.person === person).length === 1) {
      guesses.set(member, person);
    }
  }
  return guesses;
}

/** A row per member. `picks` holds what the user chose, by member id. */
export function importRows(
  group: ProviderGroup,
  people: readonly Person[],
  picks: Readonly<Record<string, string>>
): ImportRow[] {
  const members = othersIn(group);
  const guesses = guessPeople(members, people);
  return members.map((member) => {
    const id = member.external_user_id;
    const guess = guesses.get(id);
    const pick = picks[id] ?? member.people[0]?.id ?? guess ?? NEW_PERSON;
    return { member, pick, guessed: !(id in picks) && !!guess };
  });
}

/** What a row's picker offers. Someone who can't be picked stays visible, with the reason. */
export function pickOptions(
  row: ImportRow,
  rows: readonly ImportRow[],
  people: readonly Person[]
): SelectOption[] {
  const leaveOut = { value: LEAVE_OUT, label: 'Leave out' };
  const linked = row.member.people;
  if (linked.length > 0) {
    return [...linked.map((p) => ({ value: p.id, label: p.name })), leaveOut];
  }
  const takenBy = new Map(rows.filter((r) => r !== row).map((r) => [r.pick, r.member.full_name]));
  const options = [...people]
    .sort((a, b) => a.name.localeCompare(b.name))
    .map((p) => {
      const taken = takenBy.get(p.id);
      const hint = p.split_config ? 'Linked already' : taken ? `Picked for ${taken}` : undefined;
      return { value: p.id, label: p.name, hint, disabled: !!hint };
    });
  return [{ value: NEW_PERSON, label: 'Add as a new person' }, leaveOut, ...options];
}

export const importedWays = (rows: readonly ImportRow[]) =>
  rows.filter((r) => r.pick !== LEAVE_OUT).length + 1;

export const importName = (group: ProviderGroup) => cut(group.name);

function toMember({ member, pick }: ImportRow): ImportMember {
  const { external_user_id, full_name } = member;
  if (pick === LEAVE_OUT) return { external_user_id, action: ImportAction.LEAVE_OUT };
  if (pick === NEW_PERSON)
    return { external_user_id, action: ImportAction.CREATE, name: cut(full_name) };
  return { external_user_id, action: ImportAction.LINK, person_id: pick };
}

export function buildImport(
  providerId: string,
  group: ProviderGroup,
  name: string,
  rows: readonly ImportRow[]
): ImportSplitGroupRequest {
  return {
    split_provider_id: providerId,
    external_group_id: group.external_group_id,
    name: name.trim(),
    members: rows.map(toMember),
  };
}
