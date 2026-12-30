/** #326: importing a provider group, and comparing a linked group with it. */
import { describe, expect, it } from 'vitest';
import {
  ImportAction,
  SplitProviderType,
  type Person,
  type ProviderGroup,
  type ProviderGroupMember,
  type SplitGroup,
  type SplitProvider,
} from '@/api/types';
import {
  LEAVE_OUT,
  NEW_PERSON,
  buildImport,
  guessPeople,
  importableGroups,
  importedWays,
  importRows,
  pickOptions,
} from '@/features/split-groups/lib/importModel';
import { driftBlocksSync, groupDrift } from '@/features/split-groups/lib/groupDrift';
import { createBlocked, providerForGroups } from '@/features/split-groups/lib/splitGroupModel';

const person = (id: string, name: string, linkedTo?: string): Person => ({
  id,
  name,
  transaction_count: 0,
  split_config: linkedTo
    ? {
        split_provider_id: 'sw',
        provider_type: SplitProviderType.SPLITWISE,
        external_user_id: linkedTo,
      }
    : undefined,
});
const member = (
  id: string,
  full_name: string,
  over: Partial<ProviderGroupMember> = {}
): ProviderGroupMember => ({ external_user_id: id, full_name, is_you: false, people: [], ...over });

const me = member('1', 'Me Myself', { is_you: true });
const arya = member('2', 'Arya Stark', { people: [{ id: 'arya', name: 'Arya' }] });
const bran = member('3', 'Bran Stark');
const sansa = member('4', 'Sansa Stark');
const trip = (members: ProviderGroupMember[], over: Partial<ProviderGroup> = {}) => ({
  external_group_id: '77',
  name: 'Trip',
  members,
  split_groups: [],
  ...over,
});

describe('who a member probably is', () => {
  const guess = (members: ProviderGroupMember[], people: Person[]) =>
    Object.fromEntries(guessPeople(members, people));

  it('is the person with the same name, or with just their first name', () => {
    expect(guess([bran, sansa], [person('b', 'bran stark'), person('s', 'Sansa')])).toEqual({
      3: 'b',
      4: 's',
    });
  });

  it('prefers the full name over a first name', () => {
    expect(guess([bran], [person('b1', 'Bran'), person('b2', 'Bran Stark')])).toEqual({ 3: 'b2' });
  });

  it('is nobody when two people or two members fit', () => {
    expect(guess([bran], [person('b1', 'Bran'), person('b2', 'bran')])).toEqual({});
    expect(guess([bran, member('5', 'Bran Tully')], [person('b', 'Bran')])).toEqual({});
  });

  it('is never someone who is linked already', () => {
    expect(guess([bran], [person('b', 'Bran', '99')])).toEqual({});
  });
});

describe('import rows', () => {
  const people = [person('arya', 'Arya', '2'), person('b', 'Bran'), person('hodor', 'Hodor')];
  const group = trip([me, arya, bran, sansa]);

  it('leave you out, keep links, mark a guess, and add the rest as new people', () => {
    const rows = importRows(group, people, {});
    expect(rows.map((r) => [r.member.full_name, r.pick, r.guessed])).toEqual([
      ['Arya Stark', 'arya', false],
      ['Bran Stark', 'b', true],
      ['Sansa Stark', NEW_PERSON, false],
    ]);
    expect(importedWays(rows)).toBe(4);
  });

  it('follow what the user picks', () => {
    const rows = importRows(group, people, { 3: 'b', 4: LEAVE_OUT });
    expect(rows.map((r) => [r.pick, r.guessed])).toEqual([
      ['arya', false],
      ['b', false],
      [LEAVE_OUT, false],
    ]);
    expect(importedWays(rows)).toBe(3);
  });

  it('offer nobody twice, and say why someone cannot be picked', () => {
    const rows = importRows(group, people, {});
    expect(pickOptions(rows[0], rows, people).map((o) => o.value)).toEqual(['arya', LEAVE_OUT]);
    const sansas = pickOptions(rows[2], rows, people);
    expect(sansas.map((o) => [o.value, o.hint])).toEqual([
      [NEW_PERSON, undefined],
      [LEAVE_OUT, undefined],
      ['arya', 'Linked already'],
      ['b', 'Picked for Bran Stark'],
      ['hodor', undefined],
    ]);
    expect(sansas.filter((o) => o.disabled).map((o) => o.value)).toEqual(['arya', 'b']);
  });

  it('become one choice per member', () => {
    const rows = importRows(group, people, { 2: LEAVE_OUT });
    expect(buildImport('sw', group, ' Trip ', rows)).toEqual({
      split_provider_id: 'sw',
      external_group_id: '77',
      name: 'Trip',
      members: [
        { external_user_id: '2', action: ImportAction.LEAVE_OUT },
        { external_user_id: '3', action: ImportAction.LINK, person_id: 'b' },
        { external_user_id: '4', action: ImportAction.CREATE, name: 'Sansa Stark' },
      ],
    });
  });
});

it('a group that is linked already is listed but cannot be imported', () => {
  const options = importableGroups([
    trip([me, arya]),
    trip([me], {
      external_group_id: '78',
      name: 'Home',
      split_groups: [{ id: 'g', name: 'Flat' }],
    }),
  ]);
  expect(options).toEqual([
    { value: '78', label: 'Home', hint: 'Linked to Flat', disabled: true },
    { value: '77', label: 'Trip', hint: '2 members', disabled: false },
  ]);
});

describe('what differs from the provider group', () => {
  const group = (members: [string, boolean][], over: Partial<SplitGroup> = {}): SplitGroup => ({
    id: 'g',
    user_id: 'u',
    name: 'Trip',
    members: members.map(([id, has_provider_mapping]) => ({
      person_id: id,
      person_name: id,
      has_provider_mapping,
    })),
    split_ways: members.length + 1,
    config: {
      split_provider_id: 'sw',
      provider_type: SplitProviderType.SPLITWISE,
      external_group_id: '77',
    },
    transaction_count: 0,
    created_at: '',
    updated_at: '',
    ...over,
  });

  it('is nothing when both have the same people', () => {
    const drift = groupDrift(group([['arya', true]]), [trip([me, arya])]);
    expect(drift).toEqual({ gone: false, otherName: null, onlyThere: [], onlyHere: [] });
    expect(driftBlocksSync(drift)).toBe(false);
  });

  it('names who is on one side only', () => {
    const drift = groupDrift(group([['hodor', true]]), [trip([me, arya, bran], { name: 'Goa' })]);
    expect(drift).toEqual({
      gone: false,
      otherName: 'Goa',
      onlyThere: ['Arya Stark', 'Bran Stark'],
      onlyHere: ['hodor'],
    });
    expect(driftBlocksSync(drift)).toBe(true);
  });

  it('does not block for someone only on the provider, or repeat an unlinked member', () => {
    const drift = groupDrift(group([['hodor', false]]), [trip([me, bran])]);
    expect(drift).toMatchObject({ onlyThere: ['Bran Stark'], onlyHere: [] });
    expect(driftBlocksSync(drift)).toBe(false);
  });

  it('says when the provider group is gone', () => {
    const drift = groupDrift(group([]), []);
    expect(drift?.gone).toBe(true);
    expect(driftBlocksSync(drift)).toBe(true);
  });

  it('is not known for an unlinked group, or before the provider answered', () => {
    expect(groupDrift(group([], { config: undefined }), [])).toBeNull();
    expect(groupDrift(group([]), undefined)).toBeNull();
  });
});

describe('creating the group on a provider (#125)', () => {
  const connected = (id: string, provider_type: SplitProviderType): SplitProvider => ({
    id,
    provider_type,
    is_active: true,
    created_at: '',
    updated_at: '',
  });
  const splitwise = connected('sw', SplitProviderType.SPLITWISE);
  const splitpro = connected('sp', SplitProviderType.SPLITPRO);
  const group = (links: Record<string, string | undefined>) =>
    ({
      name: 'Trip',
      members: Object.entries(links).map(([person_name, split_provider_id]) => ({
        person_id: person_name,
        person_name,
        has_provider_mapping: !!split_provider_id,
        split_provider_id,
      })),
    }) as SplitGroup;

  it('goes to the provider that has groups', () => {
    expect(providerForGroups([splitpro, splitwise])).toBe(splitwise);
    expect(providerForGroups([splitpro])).toBe(splitpro);
    expect(providerForGroups([])).toBeUndefined();
  });

  it('needs everyone linked to that provider, and says who is not', () => {
    expect(createBlocked(group({ Arya: 'sw', Bran: 'sw' }), splitwise)).toBeNull();
    expect(createBlocked(group({ Arya: 'sw', Bran: 'sp', Sansa: undefined }), splitwise)).toBe(
      'Link to Splitwise first: Bran, Sansa'
    );
  });

  it('is blocked for a group of nobody and for SplitPro', () => {
    expect(createBlocked(group({}), splitwise)).toBe('Add someone to the group first.');
    expect(createBlocked(group({ Arya: 'sp' }), splitpro)).toBe('Not supported for SplitPro.');
  });
});
