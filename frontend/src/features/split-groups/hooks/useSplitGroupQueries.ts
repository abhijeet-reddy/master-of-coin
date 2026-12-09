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
    staleTime: 5 * MINUTE,
  });
