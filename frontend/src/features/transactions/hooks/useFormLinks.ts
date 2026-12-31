import { useQuery, useQueryClient } from '@tanstack/react-query';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useWatch, type UseFormReturn } from 'react-hook-form';
import { keys } from '@/api/keys';
import { getSplitMatches } from '@/api/splitLinks';
import type {
  ChangedLink,
  ProviderMatches,
  SplitLinkInput,
  SplitMatchRow,
  SplitProviderType,
  Transaction,
} from '@/api/types';
import type { TxFormValues } from '../forms/transactionForm';
import {
  isOpen,
  keptLocal,
  linkInputs,
  linkParts,
  LinkState,
  matchKey,
  matchRowOf,
  peopleByProvider,
  type LinkChoice,
  type LinkPart,
  type LinkPicks,
} from '../lib/linkChoices';
import { usePeople } from './useTxQueries';

/** Typing an amount is one look-up, not one for each digit. */
const SETTLE_MS = 500;

const lookUp = (row: SplitMatchRow) => ({
  queryKey: keys.splitMatches(matchKey(row)),
  queryFn: async (): Promise<ProviderMatches[]> => (await getSplitMatches([row]))[0].providers,
  // What the user picks from must not change under them. The save looks again.
  staleTime: Infinity,
  gcTime: 0,
  retry: false,
});

function useSettled<T>(value: T, ms: number): T {
  const [settled, setSettled] = useState(value);
  useEffect(() => {
    const timer = setTimeout(() => setSettled(value), ms);
    return () => clearTimeout(timer);
  }, [value, ms]);
  return settled;
}

export interface FormLinks {
  parts: LinkPart[];
  /** A save was refused because something is still open. */
  missing: boolean;
  /** What changed on a provider since the user looked. */
  changed: ChangedLink[];
  pick: (provider: SplitProviderType, choice: LinkChoice) => void;
  retry: () => void;
}

/** The questions about Splitwise and SplitPro for what is in the transaction form now. */
export function useFormLinks(form: UseFormReturn<TxFormValues>, editing?: Transaction) {
  const qc = useQueryClient();
  const { data: people } = usePeople();
  const values = useWatch({ control: form.control }) as TxFormValues;
  const [picks, setPicks] = useState<LinkPicks>({});
  const [missing, setMissing] = useState(false);
  const [changed, setChanged] = useState<ChangedLink[]>([]);

  const kept = useMemo(() => keptLocal(editing, people), [editing, people]);
  const row = matchRowOf(values, editing);
  const key = row && peopleByProvider(row, people).size ? matchKey(row) : null;
  const settledKey = useSettled(key, SETTLE_MS);
  const latest = useRef(row);
  latest.current = row;

  const query = useQuery({
    ...lookUp(row ?? { key: '', title: '', amount: 0, date: '' }),
    enabled: key !== null && key === settledKey,
  });
  const found = query.data;
  const failed = query.isError && !query.isFetching;

  const parts = useMemo(() => {
    const now = latest.current;
    if (!key || !now) return [];
    const all = linkParts({ row: now, people, found, failed, picks, kept });
    // An edit is usually of a split that is linked already, so nothing is announced for it.
    return editing ? all.filter((p) => p.state !== LinkState.Checking) : all;
  }, [key, people, found, failed, picks, kept, editing]);

  const pick = useCallback(
    (provider: SplitProviderType, choice: LinkChoice) => {
      const seen = found?.find((p) => p.provider_type === provider)?.seen;
      setPicks((s) => ({ ...s, [provider]: { seen, choice } }));
    },
    [found]
  );

  /** The choices to save with. Null when one is still open: then the user is shown which. */
  const settle = async (v: TxFormValues, extra: LinkPicks): Promise<SplitLinkInput[] | null> => {
    const wanted = matchRowOf(v, editing);
    if (!wanted || !peopleByProvider(wanted, people).size) return [];
    const answer = await qc.fetchQuery(lookUp(wanted)).catch(() => undefined);
    const now = linkParts({
      row: wanted,
      people,
      found: answer,
      failed: !answer,
      picks: { ...picks, ...extra },
      kept,
    });
    const open = now.some(isOpen);
    setMissing(open);
    return open ? null : linkInputs(now);
  };

  /** Nothing was saved. Ask again with what is there now. */
  const ask = (links: ChangedLink[]) => setChanged(links);
  const dismiss = () => {
    if (!changed.length) return;
    adopt(changed);
    setChanged([]);
  };
  /** Show what the save found in place of what the form had. */
  const adopt = (links: ChangedLink[]) => {
    if (!latest.current) return;
    const { queryKey } = lookUp(latest.current);
    qc.setQueryData<ProviderMatches[]>(queryKey, (old) =>
      old?.map((p) => links.find((l) => l.provider_type === p.provider_type) ?? p)
    );
  };
  const accept = (choices: Partial<Record<SplitProviderType, LinkChoice>>): LinkPicks => {
    adopt(changed);
    const extra: LinkPicks = {};
    for (const link of changed) {
      const choice = choices[link.provider_type];
      if (choice) extra[link.provider_type] = { seen: link.seen, choice };
    }
    setPicks((s) => ({ ...s, ...extra }));
    setChanged([]);
    return extra;
  };

  const links: FormLinks = {
    parts,
    missing: missing && parts.some(isOpen),
    changed,
    pick,
    retry: () => void query.refetch(),
  };
  return { links, settle, ask, accept, dismiss };
}
