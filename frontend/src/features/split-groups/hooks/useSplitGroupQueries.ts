import { useQuery } from '@tanstack/react-query';
import { keys } from '@/api/keys';
import { getProviderGroups, getSplitGroup, getSplitGroups } from '@/api/splitGroups';
import { getPeople } from '@/api/people';
import { listProviders } from '@/api/integrations';

const MINUTE = 60 * 1000;

/**
 * ⛔ NOT CACHED, AND THE REASON IS NOW BIGGER THAN IT WAS.
 *
 * `staleTime: 0`, against the global 5-minute default in `api/queryClient.ts`.
 *
 * ⛔ IT NARROWS THE WINDOW, IT DOES NOT CLOSE IT. TanStack serves the cached value
 * immediately and revalidates behind it, and `pickGroup` reads `groups.data` synchronously --
 * so a membership change made elsewhere is still missable for the length of one refetch.
 * ⇒ The honest claim is "narrowed from five minutes to the refetch latency", and the residual
 * is covered as e2e case 7 rather than asserted away here.
 *
 * Without it, membership is served from a cache that cannot see a change made anywhere else:
 * an agent or a second tab adds a fourth member, the owner logs EUR 100 to that group inside
 * five minutes, and the cached list still says three -- so 25.00 x3 is computed, stored and
 * pushed. The fourth member is billed nothing and the payer silently absorbs 20.00.
 *
 * ⇒ This mitigation existed on the deleted preview query and was NOT transferred when the
 * arithmetic moved into the client. ⛔ The hazard is strictly larger here than it was there:
 * membership now decides who is billed AND the division, not just a displayed preview.
 *
 * ⇒ And the stranger check on the server cannot cover it. That check rejects people who are
 * NOT in the group; it has nothing to say about a member who is missing from a stale list.
 */
export const useSplitGroups = () =>
  useQuery({ queryKey: keys.splitGroups.all, queryFn: getSplitGroups, staleTime: 0 });

export const useSplitGroup = (id: string) =>
  useQuery({
    queryKey: keys.splitGroups.detail(id),
    queryFn: () => getSplitGroup(id),
    enabled: !!id,
  });

export const usePeople = () => useQuery({ queryKey: keys.people.all, queryFn: getPeople });

/** Connected providers. Shares its key with Settings, so connecting one refreshes this. */
export const useSplitProviders = () =>
  useQuery({
    queryKey: [...keys.integrations, 'providers'],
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
