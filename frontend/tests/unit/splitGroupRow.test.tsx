/** #147: the badge on a split group row says when picking the group will not sync. */
import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, render } from '@testing-library/react';
import { SplitProviderType, type SplitGroup } from '@/api/types';

let providers: { id: string; provider_type?: SplitProviderType; is_active?: boolean }[] | undefined;

vi.mock('@/features/split-groups/hooks/useSplitGroupQueries', () => ({
  useSplitProviders: () => ({ data: providers }),
}));
vi.mock('@/features/split-groups/hooks/splitGroupDialogs', () => ({
  useSplitGroupDialogs: () => ({}),
}));
vi.mock('@/features/split-groups/hooks/useSplitGroupMutations', () => ({
  useUnmapSplitGroup: () => ({}),
  useCreateProviderGroup: () => ({}),
}));

const { SplitGroupRow } = await import('@/features/split-groups/components/SplitGroupRow');

const config = {
  split_provider_id: 'sw',
  provider_type: SplitProviderType.SPLITWISE,
  external_group_id: '7',
};
function text(secondMemberLinked: boolean, over: Partial<SplitGroup> = {}) {
  const group: SplitGroup = {
    id: 'g1',
    user_id: 'u1',
    name: 'Trip',
    members: [
      { person_id: 'p1', person_name: 'Ann', has_provider_mapping: true },
      { person_id: 'p2', person_name: 'Bob', has_provider_mapping: secondMemberLinked },
    ],
    split_ways: 3,
    transaction_count: 0,
    created_at: '',
    updated_at: '',
    ...over,
  };
  return render(<SplitGroupRow group={group} />).container.textContent;
}

afterEach(() => cleanup());

describe('SplitGroupRow badge', () => {
  it('counts unlinked members of a group with no provider group', () => {
    providers = [{ id: 'sw' }];
    expect(text(false)).toContain('1 unlinked');
  });

  it('stays "Not linked" when every member is linked', () => {
    providers = [{ id: 'sw' }];
    expect(text(true)).toContain('Not linked');
  });

  it('stays "Not linked" when no provider is connected', () => {
    providers = [];
    expect(text(false)).toContain('Not linked');
  });

  it('keeps the linked-group badges', () => {
    providers = undefined;
    expect(text(false, { config })).toContain('1 unlinked');
    cleanup();
    expect(text(true, { config })).toContain('Splitwise');
  });
});
