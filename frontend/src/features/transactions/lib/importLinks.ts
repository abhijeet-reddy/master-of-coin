/** Split links in an import review (#365), pure parts. */
import type { ParsedTransaction, SplitMatchRow } from '@/api/types';
import { providerLabel } from '@/features/people/lib/splitLink';
import { rowProblem } from './importModel';
import { splitProblem, type RowSplits } from './importSplits';
import { isOpen, listNames, type LinkPart } from './linkChoices';

/** The rows to look for: ticked, split, and ready to be imported. */
export function importMatchRows(
  accountId: string,
  rows: readonly ParsedTransaction[],
  selected: ReadonlySet<string>,
  splits: RowSplits
): SplitMatchRow[] {
  return rows.flatMap((r): SplitMatchRow[] => {
    const draft = splits[r.temp_id];
    if (!draft || !selected.has(r.temp_id)) return [];
    if (rowProblem(r) || splitProblem(draft, r.amount)) return [];
    return [
      {
        key: r.temp_id,
        title: r.title.trim(),
        amount: Number(r.amount),
        date: r.date,
        account_id: accountId,
        splits: draft.people.map((p) => ({ person_id: p.person_id, amount: Number(p.amount) })),
      },
    ];
  });
}

export type RowParts = Readonly<Record<string, LinkPart[]>>;

/** Rows that link to the same expense, which only one of them can. */
export function sharedPicks(
  rows: readonly ParsedTransaction[],
  parts: RowParts
): { n: number; title: string; reason: string }[] {
  const taken = new Map<string, number>();
  return rows.flatMap((r, i) =>
    (parts[r.temp_id] ?? []).flatMap(({ provider, value }) => {
      if (value?.action !== 'link') return [];
      const expense = `${provider} ${value.expense_id}`;
      const first = taken.get(expense);
      if (first === undefined) {
        taken.set(expense, i + 1);
        return [];
      }
      const reason = `Row ${first} links to the same entry on ${providerLabel(provider)}`;
      return [{ n: i + 1, title: r.title.trim(), reason }];
    })
  );
}

export interface LinkCounts {
  total: number;
  open: number;
  link: number;
  create: number;
  local: number;
  /** The providers something is open on. */
  openOn: string;
  /** The first row, from the top, with something open. */
  next?: string;
}

export function linkCounts(rows: readonly ParsedTransaction[], parts: RowParts): LinkCounts {
  const all = rows.flatMap((r) =>
    (parts[r.temp_id] ?? []).map((part) => ({ id: r.temp_id, part }))
  );
  const open = all.filter((x) => isOpen(x.part));
  const count = (action: string) => all.filter((x) => x.part.value?.action === action).length;
  return {
    total: all.length,
    open: open.length,
    link: count('link'),
    create: count('create'),
    local: count('local'),
    openOn: listNames([...new Set(open.map((x) => providerLabel(x.part.provider)))]),
    next: open[0]?.id,
  };
}
