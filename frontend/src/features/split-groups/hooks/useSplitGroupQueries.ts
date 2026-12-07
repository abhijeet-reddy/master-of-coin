import { useQuery } from '@tanstack/react-query';
import { keys } from '@/api/keys';
import { getProviderGroups, getSplitGroup, getSplitGroups } from '@/api/splitGroups';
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
