/**
 * Splits on the rows of an import review (#367), pure parts. The rules are those of the
 * transaction form (`forms/splitForm.ts`); what is new here is that shares follow the row.
 */
import type { ParsedTransaction } from '@/api/types';
import { toNumber } from '@/lib/format';
import { splitFormSchema, type SplitFormValues, type SplitShare } from '../forms/splitForm';
import { equalGroupShares, equalRepayments, equalSplits, round2 } from './ledger';

/** `equal` shares follow the row's amount. Typing a share makes them `manual`. */
export type ShareMode = 'equal' | 'manual';

export interface SplitDraft {
  /** The saved group, or '' for people picked one by one. */
  groupId: string;
  people: SplitShare[];
  mode: ShareMode;
}
/** Keyed by temp_id. Only entries of selected rows count. */
export type RowSplits = Readonly<Record<string, SplitDraft>>;

/** Who to split a row with. */
export interface SplitWith {
  groupId: string;
  personIds: readonly string[];
}

/** A row's amount as the split form takes it. Money in is a repayment. */
export const splitSide = (amount: string): Pick<SplitFormValues, 'kind' | 'amount'> => {
  const n = toNumber(amount);
  return {
    kind: n > 0 ? 'income' : 'expense',
    amount: Number.isFinite(n) ? String(Math.abs(n)) : '',
  };
};

/** Equal shares of a row for `count` people. */
export function equalShares(
  { kind, amount }: Pick<SplitFormValues, 'kind' | 'amount'>,
  count: number,
  grouped: boolean
): string[] {
  const total = Number(amount) || 0;
  if (kind === 'income') return equalRepayments(total, count);
  return grouped ? equalGroupShares(total, count) : equalSplits(total, count);
}

export function equalDraft(amount: string, { groupId, personIds }: SplitWith): SplitDraft {
  const shares = equalShares(splitSide(amount), personIds.length, !!groupId);
  return {
    groupId,
    people: personIds.map((person_id, i) => ({ person_id, amount: shares[i] })),
    mode: 'equal',
  };
}

/** The draft after its row's amount changed. Shares set by hand stay, and are checked again. */
export const followAmount = (draft: SplitDraft, amount: string): SplitDraft =>
  draft.mode === 'manual'
    ? draft
    : equalDraft(amount, {
        groupId: draft.groupId,
        personIds: draft.people.map((p) => p.person_id),
      });

/** Why the row can't be imported with this split, in the words of the transaction form. */
export function splitProblem(draft: SplitDraft, amount: string): string | null {
  if (draft.people.length === 0) return 'Add someone, or turn the split off';
  const checked = splitFormSchema.safeParse({
    ...splitSide(amount),
    split_group_id: draft.groupId,
    splits: draft.people,
  });
  if (checked.success) return null;
  const [issue] = checked.error.issues;
  const person = issue.path[0] === 'splits' ? issue.path[1] : undefined;
  return typeof person === 'number' ? `Person ${person + 1}: ${issue.message}` : issue.message;
}

/** What the people of a split owe, or paid back, together. */
export const sharedTotal = (draft: SplitDraft): number =>
  round2(draft.people.reduce((sum, p) => sum + (Number(p.amount) || 0), 0));

export interface SplitTotals {
  /** Rows with a split. */
  rows: number;
  /** Other people's part of what the user paid. */
  shared: number;
  /** What came back from other people. */
  repaid: number;
  problems: { n: number; title: string; reason: string }[];
}

/** The splits that will be imported, from the rows as edited. */
export function splitTotals(
  rows: readonly ParsedTransaction[],
  selected: ReadonlySet<string>,
  splits: RowSplits
): SplitTotals {
  const out: SplitTotals = { rows: 0, shared: 0, repaid: 0, problems: [] };
  rows.forEach((r, i) => {
    const draft = splits[r.temp_id];
    if (!draft || !selected.has(r.temp_id)) return;
    out.rows += 1;
    const side = splitSide(r.amount).kind === 'income' ? 'repaid' : 'shared';
    out[side] = round2(out[side] + sharedTotal(draft));
    const reason = splitProblem(draft, r.amount);
    if (reason) out.problems.push({ n: i + 1, title: r.title.trim(), reason });
  });
  return out;
}

const names = new Intl.ListFormat('en-GB', { style: 'long', type: 'conjunction' });
const NAMED = 3;

/** "Arya, Bran and Jon", or "Arya, Bran and 3 others". */
export function whoIn(people: readonly string[]): string {
  if (people.length <= NAMED) return names.format(people);
  const shown = people.slice(0, NAMED - 1);
  return names.format([...shown, `${people.length - shown.length} others`]);
}
