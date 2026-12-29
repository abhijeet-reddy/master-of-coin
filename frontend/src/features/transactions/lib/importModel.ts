/**
 * CSV and bank-sync import, pure parts. Rows are keyed by `temp_id` end to
 * end: edits, selection, the summary and the bank sync metadata all follow
 * the id, so editing a row's title or amount neither drops it from the
 * summary nor unlinks it from its bank transaction (both v1 bugs).
 */
import type {
  BankSyncMetadata,
  BulkCreateRequest,
  BulkCreateResponse,
  ImportSummary,
  ParsedTransaction,
} from '@/api/types';
import { toNumber } from '@/lib/format';
import {
  buildConvertRequest,
  counterpartReady,
  type CounterpartDraft,
} from '../forms/transferForm';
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

/** Valid rows start selected, unless they look like a transaction the user already has. */
export function defaultSelection(rows: readonly ParsedTransaction[]): Set<string> {
  return new Set(
    rows
      .filter((r) => r.is_valid && !r.is_potential_duplicate && !hasMatches(r))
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

/** The rows the request creates, in the order it sends them. */
const submittedRows = (rows: readonly ParsedTransaction[], selected: ReadonlySet<string>) =>
  rows.filter((r) => selected.has(r.temp_id));

/**
 * Names a row the server answered about. `index` counts the submitted rows only, so it is not
 * the row's place in the review once a row was left out (#189).
 */
export function submittedRowName(
  rows: readonly ParsedTransaction[],
  selected: ReadonlySet<string>,
  index: number
): string {
  const row = submittedRows(rows, selected)[index];
  return row ? `Row ${rows.indexOf(row) + 1}, ${row.title.trim()}` : 'A row';
}

/**
 * Rows the server left out because they were already imported. It lists them in `errors` and
 * never counts them in `failed` (#215).
 */
export const skippedCount = (result: BulkCreateResponse['data']): number =>
  result.errors?.length ?? 0;

/**
 * The bulk-create request for the selected rows, in their original order.
 * `bank_sync_metadata.external_transaction_ids` must stay parallel to
 * `transactions`, so each selected row's external id is looked up by its
 * temp_id (the metadata list is parallel to the ORIGINAL rows). Rows linked to
 * an existing transaction go in `bank_sync_metadata.links` and create nothing.
 * A transfer row carries its other side in `transfer`.
 */
export function buildBulkRequest(
  accountId: string,
  original: readonly ParsedTransaction[],
  edits: RowEdits,
  selected: ReadonlySet<string>,
  metadata?: BankSyncMetadata,
  choices: RowChoices = {},
  transfers: RowTransfers = {}
): BulkCreateRequest {
  const externalByTemp = new Map<string, string>();
  if (metadata) {
    original.forEach((r, i) => {
      const ext = metadata.external_transaction_ids[i];
      if (ext) externalByTemp.set(r.temp_id, ext);
    });
  }
  const chosen = submittedRows(applyEdits(original, edits), selected);
  const request: BulkCreateRequest = {
    account_id: accountId,
    transactions: chosen.map((r) => ({
      account_id: accountId,
      title: r.title.trim(),
      amount: Number(r.amount),
      date: r.date,
      ...(r.category_id ? { category_id: r.category_id } : {}),
      ...(r.notes?.trim() ? { notes: r.notes.trim() } : {}),
      ...(transfers[r.temp_id] ? { transfer: buildConvertRequest(transfers[r.temp_id]) } : {}),
    })),
  };
  if (metadata) {
    // A bank row sent without its external id would import unlinked and come
    // back as new on the next sync (#70), so refuse rather than drop the link.
    const externalId = (r: ParsedTransaction) => {
      const ext = externalByTemp.get(r.temp_id);
      if (!ext) throw new Error(`"${r.title.trim()}" lost its bank link. Run the sync again.`);
      return ext;
    };
    const links = original.flatMap((r) => {
      const c = choices[r.temp_id];
      return c?.action === MatchAction.Link
        ? [{ external_transaction_id: externalId(r), transaction_id: c.transactionId }]
        : [];
    });
    request.bank_sync_metadata = {
      bank_provider_id: metadata.bank_provider_id,
      external_transaction_ids: chosen.map(externalId),
      ...(links.length ? { links } : {}),
    };
  }
  return request;
}
