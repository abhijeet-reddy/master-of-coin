/**
 * CSV and bank-sync import, pure parts. Rows are keyed by `temp_id` end to
 * end: edits, selection and the summary all follow the id. A bank row's
 * `temp_id` is the bank's own id for it, so editing its title or amount
 * neither drops it from the summary nor unlinks it from its bank
 * transaction (both v1 bugs).
 */
import {
  Direction,
  type BulkCreateRequest,
  type ImportSummary,
  type ParsedTransaction,
  type SplitLinkInput,
} from '@/api/types';
import type { BankImportItem, BankImportReport, BankImportRequest } from '@/api/types/bankProvider';
import { toNumber } from '@/lib/format';
import {
  buildConvertRequest,
  counterpartReady,
  type CounterpartDraft,
} from '../forms/transferForm';
import type { RowSplits } from './importSplits';
import { round2 } from './ledger';

export type RowEdit = Partial<
  Pick<ParsedTransaction, 'title' | 'amount' | 'date' | 'category_id' | 'notes'>
>;
export type RowEdits = Readonly<Record<string, RowEdit>>;

/** What to do with a bank row that may already be in the ledger (#183). */
export enum MatchAction {
  Link = 'link',
  New = 'new',
  Skip = 'skip',
}
export type RowChoice =
  | { action: MatchAction.Link; transactionId: string }
  | { action: MatchAction.New }
  | { action: MatchAction.Skip };
/** Keyed by temp_id. A row with matches and no entry is still waiting for the user. */
export type RowChoices = Readonly<Record<string, RowChoice>>;

/** A row that is one side of a transfer (#184). */
export interface TransferDraft extends CounterpartDraft {
  /** The category set by marking the row, so unmarking can take it back. */
  filledCategory?: string;
}
/** Keyed by temp_id. Only entries of selected rows count. */
export type RowTransfers = Readonly<Record<string, TransferDraft>>;

/** How many selected rows are transfers, and how many of those still need an answer. */
export function transferCounts(selected: ReadonlySet<string>, transfers: RowTransfers) {
  const drafts = Object.entries(transfers).filter(([id]) => selected.has(id));
  return { total: drafts.length, open: drafts.filter(([, d]) => !counterpartReady(d)).length };
}

/** Existing transaction id -> the row number (from 1) that uses it as its other side. */
export function takenCounterparts(
  rows: readonly ParsedTransaction[],
  selected: ReadonlySet<string>,
  transfers: RowTransfers
): Map<string, number> {
  const out = new Map<string, number>();
  rows.forEach((r, i) => {
    const id = selected.has(r.temp_id) ? transfers[r.temp_id]?.candidateId : null;
    if (id) out.set(id, i + 1);
  });
  return out;
}

/** Rows the user has to decide on, because an existing transaction looks the same. */
export const hasMatches = (r: ParsedTransaction) => !!r.matches?.length;

/** Existing transaction id -> the row number (from 1) that is being linked to it. */
export function linkedRows(
  rows: readonly ParsedTransaction[],
  choices: RowChoices
): Map<string, number> {
  const out = new Map<string, number>();
  rows.forEach((r, i) => {
    const c = choices[r.temp_id];
    if (c?.action === MatchAction.Link) out.set(c.transactionId, i + 1);
  });
  return out;
}

/** The submit button: what is created and what is only linked. */
export function importLabel(create: number, link: number): string {
  const rows = (n: number) => `${n} ${n === 1 ? 'row' : 'rows'}`;
  if (link === 0) return `Import ${rows(create)}`;
  return create === 0 ? `Link ${rows(link)}` : `Import ${create}, link ${link}`;
}

/** The rows as the user sees them: originals with edits laid over. */
export function applyEdits(
  rows: readonly ParsedTransaction[],
  edits: RowEdits
): ParsedTransaction[] {
  return rows.map((r) => (edits[r.temp_id] ? { ...r, ...edits[r.temp_id] } : r));
}

/** The amount as money in or money out, whichever it was. */
export const asDirection = (amount: string, to: Direction) =>
  (to === Direction.Out ? '-' : '') + amount.trim().replace(/^[-+]\s*/, '');

/** The same patch laid over every selected row; the other rows and their edits stay as they are. */
export function editSelected(
  edits: RowEdits,
  selected: ReadonlySet<string>,
  patch: RowEdit
): RowEdits {
  const next: Record<string, RowEdit> = { ...edits };
  for (const id of selected) next[id] = { ...next[id], ...patch };
  return next;
}

/**
 * Valid rows start selected, unless they look like a transaction the user already has, or are
 * still pending at the bank.
 */
export function defaultSelection(rows: readonly ParsedTransaction[]): Set<string> {
  return new Set(
    rows
      .filter((r) => r.is_valid && !r.is_potential_duplicate && !r.is_pending && !hasMatches(r))
      .map((r) => r.temp_id)
  );
}

/** "Select all" leaves rows with matches alone: only their own choice can import them. */
export function toggleAllRows(
  rows: readonly ParsedTransaction[],
  selected: ReadonlySet<string>,
  on: boolean
): Set<string> {
  return new Set(
    rows.filter((r) => (hasMatches(r) ? selected.has(r.temp_id) : on)).map((r) => r.temp_id)
  );
}

/** Totals of the SELECTED rows, computed from the EDITED values. A transfer is no income or spending. */
export function importSummary(
  rows: readonly ParsedTransaction[],
  selected: ReadonlySet<string>,
  transfers: RowTransfers = {}
): ImportSummary {
  const out = { total: 0, income: 0, expenses: 0, duplicates: 0, invalid: 0 };
  for (const r of rows) {
    if (!selected.has(r.temp_id)) continue;
    const n = toNumber(r.amount);
    out.total += 1;
    if (Number.isFinite(n) && !transfers[r.temp_id]) {
      if (n > 0) out.income += n;
      else out.expenses += Math.abs(n);
    }
    if (r.is_potential_duplicate) out.duplicates += 1;
    if (!r.is_valid || !Number.isFinite(n) || !r.title.trim()) out.invalid += 1;
  }
  return { ...out, income: round2(out.income), expenses: round2(out.expenses) };
}

/** Row-level problems after editing: empty title, bad amount, bad date. */
export function rowProblem(r: ParsedTransaction): string | null {
  if (!r.title.trim()) return 'Title is required';
  if (!Number.isFinite(Number(r.amount)) || r.amount.trim() === '') return 'Amount is not a number';
  if (!/^\d{4}-\d{2}-\d{2}/.test(r.date)) return 'Date is not valid';
  return null;
}

/** What rows can be besides plain transactions. A row is never in both. */
export interface RowExtras {
  transfers?: RowTransfers;
  splits?: RowSplits;
  /** What to do with each row's split on Splitwise and SplitPro. */
  links?: Readonly<Record<string, SplitLinkInput[]>>;
}

function splitRequest(draft: RowSplits[string] | undefined) {
  if (!draft) return {};
  return {
    splits: draft.people.map((p) => ({ person_id: p.person_id, amount: Number(p.amount) })),
    ...(draft.groupId ? { split_group_id: draft.groupId } : {}),
  };
}

/** The fields every ticked row is created with, in the original order. */
const createdRows = (
  original: readonly ParsedTransaction[],
  edits: RowEdits,
  selected: ReadonlySet<string>,
  { transfers = {}, splits = {}, links = {} }: RowExtras
) =>
  applyEdits(original, edits)
    .filter((r) => selected.has(r.temp_id))
    .map((r) => ({
      id: r.temp_id,
      fields: {
        title: r.title.trim(),
        amount: Number(r.amount),
        date: r.date,
        ...(r.category_id ? { category_id: r.category_id } : {}),
        ...(r.notes?.trim() ? { notes: r.notes.trim() } : {}),
        ...(transfers[r.temp_id] ? { transfer: buildConvertRequest(transfers[r.temp_id]) } : {}),
        ...splitRequest(splits[r.temp_id]),
        ...(links[r.temp_id]?.length ? { split_links: links[r.temp_id] } : {}),
      },
    }));

/** The request for the ticked rows of a file. A transfer row carries its other side, a split its people. */
export function buildBulkRequest(
  accountId: string,
  original: readonly ParsedTransaction[],
  edits: RowEdits,
  selected: ReadonlySet<string>,
  extras: RowExtras = {}
): BulkCreateRequest {
  return {
    account_id: accountId,
    transactions: createdRows(original, edits, selected, extras).map(({ fields }) => ({
      account_id: accountId,
      ...fields,
    })),
  };
}

/**
 * The request for the reviewed rows of a bank sync. Every row goes with the bank's id, so the
 * next sync knows it (#70). Rows linked to an existing transaction create nothing.
 */
export function buildBankImport(
  original: readonly ParsedTransaction[],
  edits: RowEdits,
  selected: ReadonlySet<string>,
  choices: RowChoices = {},
  extras: RowExtras = {}
): BankImportRequest {
  return {
    transactions: createdRows(original, edits, selected, extras).map(({ id, fields }) => ({
      external_transaction_id: id,
      ...fields,
    })),
    links: original.flatMap((r) => {
      const c = choices[r.temp_id];
      return c?.action === MatchAction.Link
        ? [{ external_transaction_id: r.temp_id, transaction_id: c.transactionId }]
        : [];
    }),
  };
}

export interface ImportProblem {
  id: string;
  /** The row as the review showed it: "Row 4, Netflix". */
  name: string;
  reason: string;
}

/** The rows of a bank import that did not go as asked: failed, then not sent, then skipped. */
export function importProblems(
  report: BankImportReport,
  rows: readonly ParsedTransaction[]
): ImportProblem[] {
  const place = new Map(rows.map((r, i) => [r.temp_id, i]));
  const named = (
    picked: (item: BankImportItem) => boolean,
    reason: (i: BankImportItem) => string
  ) =>
    report.items.filter(picked).map((item) => {
      const i = place.get(item.external_transaction_id);
      return {
        id: item.external_transaction_id,
        name: i === undefined ? (item.title ?? 'A row') : `Row ${i + 1}, ${rows[i].title.trim()}`,
        reason: reason(item),
      };
    });
  return [
    ...named(
      (i) => i.status === 'failed',
      (i) => i.error ?? 'Could not be saved.'
    ),
    ...named(
      (i) => !!i.sync_error,
      (i) => `Imported, but its split was not sent. ${i.sync_error}`
    ),
    ...named(
      (i) => i.status === 'skipped',
      () => 'Already imported, skipped.'
    ),
  ];
}
