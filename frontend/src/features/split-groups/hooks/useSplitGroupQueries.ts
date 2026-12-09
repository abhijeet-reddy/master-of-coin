import { useQuery } from '@tanstack/react-query';
import { keys } from '@/api/keys';
import {
  getProviderGroups,
  getSplitGroup,
  getSplitGroupPreview,
  getSplitGroups,
} from '@/api/splitGroups';
import { getPeople } from '@/api/people';
import { listProviders } from '@/api/integrations';

const MINUTE = 60 * 1000;

export const useSplitGroups = () =>
  useQuery({ queryKey: keys.splitGroups.all, queryFn: getSplitGroups });

export const useSplitGroup = (id: string) =>
  useQuery({
    queryKey: keys.splitGroups.detail(id),
    queryFn: () => getSplitGroup(id),
    enabled: !!id,
  });

export const usePeople = () => useQuery({ queryKey: keys.people.all, queryFn: getPeople });

export const useSplitProviders = () =>
  useQuery({
    queryKey: ['split-providers'],
    queryFn: listProviders,
    staleTime: 5 * MINUTE,
  });

/**
 * The groups that exist on a provider, for picking a mapping.
 *
 * Only Splitwise answers this; the backend returns a 400 for SplitPro, which surfaces
 * as a query error the dialog renders as "this provider cannot list its groups".
 */
export const useProviderGroups = (providerId: string | null) =>
  useQuery({
    queryKey: keys.splitGroups.providerGroups(providerId ?? 'none'),
    queryFn: () => getProviderGroups(providerId as string),
    enabled: !!providerId,
    staleTime: 5 * MINUTE,
    retry: false,
  });

/**
 * Server-derived shares for a group at a given amount, for DISPLAY only.
 *
 * Disabled until there is both a group and a non-zero amount, so picking a group before
 * typing an amount costs nothing. Keyed on (group, amount) so React Query caches each
 * amount rather than refetching as the user retypes the same figure.
 */
export const useSplitGroupPreview = (groupId: string | null, amount: number) =>
  useQuery({
    queryKey: keys.splitGroups.preview(groupId ?? 'none', amount),
    queryFn: () => getSplitGroupPreview(groupId as string, amount),
    enabled: !!groupId && amount > 0,
    // ⛔ NOT cached. The previous `staleTime: 5 * MINUTE` was keyed on (group, amount)
    // only, so it could not see a MEMBERSHIP change — and `adjustShares` copies the
    // previewed rows straight into the submitted splits, which makes a stale member list
    // into stored money.
    //
    // In-app edits were already covered: `refresh()` invalidates `['split-groups']`,
    // which is a prefix of this key, and `invalidateQueries` is prefix-matching. The
    // residual was a membership change on ANOTHER surface — a second tab, or an agent
    // writing through the API — then Adjust shares within five minutes. Narrow, and the
    // consequence is a wrong person billed or a 422 on create.
    //
    // A membership version in the key would also work and is strictly more code. This
    // endpoint is a read with no side effects over three cheap queries, so the cache was
    // buying very little against that.
    staleTime: 0,
  });
