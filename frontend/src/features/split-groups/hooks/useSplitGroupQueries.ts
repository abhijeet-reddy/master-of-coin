import { useQuery } from '@tanstack/react-query';
import { keys } from '@/api/keys';
import {
  getProviderGroups,
  getSplitGroup,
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

// ⛔ useSplitGroupPreview WAS HERE, and so was the endpoint it called.
//
// The preview route was deleted from the backend by the 2026-12-12 ruling (the frontend
// calculates now, so there is nothing to ask the server for). This hook, its client function,
// its two response types and its query key all survived the endpoint -- a complete dead chain
// that would have 404ed had anything called it. Nothing did: it was never used by a component
// and never re-exported from the feature's public surface.
//
// ⇒ Its doc still asserted "all calculation happens on the backend and the client only
// displays it", which is the 7 Dec ruling, superseded on 12 Dec. Shares are computed in
// `features/transactions/lib/ledger.ts` and displayed from the form's own rows.
