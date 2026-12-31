/** The questions about Splitwise and SplitPro for the splits of an import review (#365). */
import { keepPreviousData, useQuery, useQueryClient } from '@tanstack/react-query';
import { useCallback, useMemo, useState } from 'react';
import { keys } from '@/api/keys';
import { getSplitMatches } from '@/api/splitLinks';
import type {
  ChangedLink,
  ParsedTransaction,
  ProviderMatches,
  SplitLinkInput,
  SplitMatchRow,
  SplitProviderType,
} from '@/api/types';
import { importMatchRows } from '../lib/importLinks';
import type { RowSplits } from '../lib/importSplits';
import {
  isOpen,
  linkInputs,
  linkParts,
  LinkState,
  matchKey,
  peopleByProvider,
  type LinkChoice,
  type LinkPart,
  type LinkPicks,
} from '../lib/linkChoices';
import { usePeople } from './useTxQueries';
import { useSettled } from './useSettled';

const SETTLE_MS = 500;
const NOTHING_KEPT = new Set<SplitProviderType>();

/** What was found for each row, and the row it was found for. */
type Found = Record<string, { asked: string; providers: ProviderMatches[] }>;

/** One look-up for all of them, because rows compete for the same expense. */
async function lookUp(rows: SplitMatchRow[]): Promise<Found> {
  const answers = await getSplitMatches(rows);
  const asked = new Map(rows.map((r) => [r.key, matchKey(r)]));
  return Object.fromEntries(
    answers.map((a) => [a.key, { asked: asked.get(a.key) ?? '', providers: a.providers }])
  );
}

export interface ImportLinksInput {
  accountId: string;
  /** The rows as edited. */
  rows: readonly ParsedTransaction[];
  selected: ReadonlySet<string>;
  splits: RowSplits;
}

export function useImportLinks({ accountId, rows, selected, splits }: ImportLinksInput) {
  const qc = useQueryClient();
  const { data: people } = usePeople();
  const [picks, setPicks] = useState<Record<string, LinkPicks>>({});

  const wanted = useMemo(
    () =>
      importMatchRows(accountId, rows, selected, splits).filter(
        (r) => peopleByProvider(r, people).size > 0
      ),
    [accountId, rows, selected, splits, people]
  );
  const key = JSON.stringify(wanted.map((r) => [r.key, matchKey(r)]));
  const settled = useSettled(key, SETTLE_MS);
  const queryKey = keys.splitMatches(key);
  const query = useQuery({
    queryKey,
    queryFn: () => lookUp(wanted),
    enabled: wanted.length > 0 && key === settled,
    // Rows that did not change keep their answer while another one is looked up.
    placeholderData: keepPreviousData,
    // What the user picks from must not change under them. The import looks again.
    staleTime: Infinity,
    gcTime: 0,
    retry: false,
  });
  const found = query.data;
  const failed = query.isError && !query.isFetching;

  const parts = useMemo(() => {
    const out: Record<string, LinkPart[]> = {};
    for (const row of wanted) {
      const answer = found?.[row.key];
      out[row.key] = linkParts({
        row,
        people,
        found: answer?.asked === matchKey(row) ? answer.providers : undefined,
        failed,
        picks: picks[row.key] ?? {},
        kept: NOTHING_KEPT,
      });
    }
    return out;
  }, [wanted, found, failed, people, picks]);

  const pick = useCallback(
    (id: string, part: LinkPart, choice: LinkChoice) =>
      setPicks((s) => ({
        ...s,
        [id]: { ...s[id], [part.provider]: { seen: part.now?.seen, choice } },
      })),
    []
  );

  /** What to send with each row. */
  const inputs = useMemo(
    () =>
      Object.fromEntries(
        Object.entries(parts).map(([id, all]): [string, SplitLinkInput[]] => [id, linkInputs(all)])
      ),
    [parts]
  );

  /** The import found something else than the review shows. `ids` are the rows it was sent. */
  const adopt = (changed: readonly ChangedLink[], ids: readonly string[]) =>
    qc.setQueryData<Found>(queryKey, (old) => {
      if (!old) return old;
      const next = { ...old };
      for (const link of changed) {
        const id = ids[link.index];
        const row = next[id];
        if (!row) continue;
        const providers = row.providers.map((p) =>
          p.provider_type === link.provider_type ? link : p
        );
        next[id] = { ...row, providers };
      }
      return next;
    });

  const all = Object.values(parts).flat();
  return {
    parts,
    inputs,
    pick,
    adopt,
    retry: () => void query.refetch(),
    looking: all.some((p) => p.state === LinkState.Checking),
    open: all.filter(isOpen).length,
  };
}

export type ImportLinksApi = ReturnType<typeof useImportLinks>;
