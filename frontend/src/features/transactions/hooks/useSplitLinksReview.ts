/** Everything that waits for a choice, and answering it (#365). */
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { useMemo, useState } from 'react';
import { keys } from '@/api/keys';
import { getWaitingLinks, getWaitingMatches, resolveLinks } from '@/api/splitLinks';
import type { ResolvedLink, ResolveLink, WaitingLink } from '@/api/types';
import { toastFailure } from '@/lib/toastFailure';
import { toast } from '@/ui';
import { LinkState, listNames, type LinkChoice, type LinkPart } from '../lib/linkChoices';
import { invalidateAfterWrite } from './useTxMutations';

const MINUTE = 60_000;

/** What waits, for the page, the Transactions header and the alert. Asks no provider. */
export function useWaitingLinks() {
  return useQuery({
    queryKey: keys.splitLinks.all,
    queryFn: getWaitingLinks,
    staleTime: MINUTE,
  });
}

export interface WaitingRow {
  link: WaitingLink;
  part: LinkPart;
}

const count = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;

function report(results: ResolvedLink[]) {
  const done = results.filter((r) => r.status !== 'waiting' && r.status !== 'changed').length;
  const changed = results.filter((r) => r.status === 'changed').length;
  const failed = results.filter((r) => r.status === 'waiting');
  if (done) toast.success(`${count(done, 'choice', 'choices')} saved`);
  if (changed)
    toast.info(`${count(changed, 'split needs', 'splits need')} another look`, {
      description: 'Something changed on the other side since you looked. Nothing was done.',
    });
  if (failed.length)
    toast.error(`${count(failed.length, 'choice', 'choices')} did not work`, {
      description: failed[0].detail ?? 'The reason is on the row.',
    });
}

/** The page: each row with what its provider has now, and one save for all that is picked. */
export function useSplitLinksReview() {
  const qc = useQueryClient();
  const [picks, setPicks] = useState<Record<string, { seen?: string; choice: LinkChoice }>>({});
  const waiting = useWaitingLinks();
  const links = waiting.data;
  const matchesKey = keys.splitLinks.matches((links ?? []).map((l) => l.id));
  const matches = useQuery({
    queryKey: matchesKey,
    queryFn: () => getWaitingMatches(false),
    enabled: !!links?.length,
    // Looked up when the page opens, and not changed under the user while it is.
    staleTime: Infinity,
    gcTime: 0,
    retry: false,
  });
  const lookAgain = useMutation({
    mutationFn: () => getWaitingMatches(true),
    onSuccess: (found) => qc.setQueryData(matchesKey, found),
    onError: (e) => toastFailure('Could not check again', e),
  });

  const looking = matches.isFetching || lookAgain.isPending;
  const rows = useMemo<WaitingRow[] | undefined>(
    () =>
      links?.map((link) => {
        const base = { provider: link.provider_type, who: listNames(link.people), value: null };
        const now = matches.data?.find((m) => m.id === link.id);
        if (!now && looking) return { link, part: { ...base, state: LinkState.Checking } };
        if (!now || now.status === 'unreachable')
          return { link, part: { ...base, state: LinkState.Down } };
        if (now.status !== 'checked')
          return { link, part: { ...base, state: LinkState.Blocked, now } };
        const pick = picks[link.id];
        const value = pick && pick.seen === now.seen ? pick.choice : now.preselected;
        return { link, part: { ...base, state: LinkState.Ready, now, value } };
      }),
    [links, matches.data, looking, picks]
  );
  const answers = (rows ?? []).flatMap(({ link, part }): ResolveLink[] =>
    part.value ? [{ id: link.id, ...part.value, seen: part.now?.seen }] : []
  );

  const save = useMutation({
    mutationFn: () => resolveLinks(answers),
    onSuccess: report,
    onError: (e) => toastFailure('Could not save the choices', e),
    // Also after an error: a request that timed out may have done some of them.
    onSettled: () => invalidateAfterWrite(qc),
  });

  return {
    query: waiting,
    rows,
    answers,
    pick: (id: string, seen: string | undefined, choice: LinkChoice) =>
      setPicks((s) => ({ ...s, [id]: { seen, choice } })),
    retry: () => lookAgain.mutate(),
    save: () => save.mutate(),
    saving: save.isPending,
  };
}
