/**
 * Import state machine: upload, preview (edit and pick rows), done. A file is imported by one
 * request. A bank sync is imported by a background job, with a step that follows it (#57).
 */
import { useMutation, useQueryClient } from '@tanstack/react-query';
import { useCallback, useMemo, useReducer } from 'react';
import { retryBankImport, startBankImport } from '@/api/bankProviders';
import { toApiError } from '@/api/client';
import { bulkCreateTransactions, checkStatementRows, parseCSV } from '@/api/statementImport';
import type {
  BulkCreateResponse,
  CurrencyCode,
  Direction,
  ParsedTransaction,
  Statement,
} from '@/api/types';
import type { LeftOut } from '../lib/csvColumns';
import { isFinished, trackBankImport, useBankImportJob } from '@/lib/bankImportJobs';
import { toast } from '@/ui';
import { localDay } from '../lib/datetime';
import {
  applyEdits,
  asDirection,
  buildBankImport,
  buildBulkRequest,
  defaultSelection,
  editSelected,
  importSummary,
  MatchAction,
  toggleAllRows,
  transferCounts,
  type RowChoice,
  type RowChoices,
  type RowEdit,
  type RowEdits,
  type RowTransfers,
} from '../lib/importModel';
import {
  equalDraft,
  followAmount,
  splitTotals,
  type RowSplits,
  type SplitDraft,
  type SplitWith,
} from '../lib/importSplits';
import { emptyCounterpart, type CounterpartDraft } from '../forms/transferForm';
import { sharedPicks } from '../lib/importLinks';
import { useImportLinks } from './useImportLinks';
import { invalidateAfterWrite } from './useTxMutations';

export enum ImportStep {
  Upload = 'upload',
  /** Only for a CSV whose columns are new. The dialog puts it between upload and review. */
  Columns = 'columns',
  Preview = 'preview',
  Importing = 'importing',
  Done = 'done',
}

export const FILE_STEPS = [
  { step: ImportStep.Upload, label: 'Upload' },
  { step: ImportStep.Preview, label: 'Review' },
  { step: ImportStep.Done, label: 'Done' },
] as const;

export const COLUMN_STEPS = [
  FILE_STEPS[0],
  { step: ImportStep.Columns, label: 'Columns' },
  ...FILE_STEPS.slice(1),
] as const;

export const BANK_STEPS = [
  { step: ImportStep.Preview, label: 'Review' },
  { step: ImportStep.Importing, label: 'Importing' },
  { step: ImportStep.Done, label: 'Done' },
] as const;

/** Rows handed in by another feature (a bank sync), skipping the upload step. */
export interface ImportPreload {
  rows: ParsedTransaction[];
  accountId: string;
  /** The bank sync the rows came from; each row's `temp_id` is the bank's id for it. */
  syncJobId?: string;
}

/** The rows of a CSV whose columns are matched, and the lines that gave none. */
export interface CsvRows extends Pick<Statement, 'currency' | 'rows'> {
  leftOut: LeftOut[];
  /** What every row counts as, when the file doesn't say which are money in. */
  oneWay: Direction | null;
}
/** A CSV in the fixed layout, which the server reads, or rows that are read already. */
export type ImportSource = File | Statement | CsvRows;

interface State {
  /** Where the user is. A running bank import moves on by itself, see `step` below. */
  step: ImportStep;
  accountId: string;
  rows: ParsedTransaction[];
  edits: RowEdits;
  /** Rows that will be created. Linked rows are never in here. */
  selected: ReadonlySet<string>;
  choices: RowChoices;
  transfers: RowTransfers;
  splits: RowSplits;
  /** The bank sync the rows came from. */
  syncJobId?: string;
  /** The PDF the rows came from, with the totals it prints. */
  statement?: Statement;
  /** Lines of the CSV that are not among the rows. */
  leftOut?: LeftOut[];
  /** Set when the CSV doesn't say which rows are money in. */
  oneWay?: { plain: Direction; currency: CurrencyCode };
  /** The job importing them, once it is queued. */
  importJobId: string | null;
  result: BulkCreateResponse['data'] | null;
}

type Action =
  | { type: 'account'; accountId: string }
  | ({ type: 'load' } & Pick<State, 'statement' | 'leftOut' | 'oneWay'> & ImportPreload)
  | { type: 'direction'; to: Direction; checked: ReadonlyMap<string, ParsedTransaction> }
  | { type: 'edit'; id: string; patch: RowEdit }
  | { type: 'editSelected'; patch: RowEdit }
  | { type: 'toggle'; id: string; on: boolean }
  | { type: 'toggleAll'; on: boolean }
  | { type: 'choose'; id: string; choice: RowChoice }
  | { type: 'markTransfer'; id: string; on: boolean; categoryId?: string }
  | { type: 'counterpart'; id: string; patch: Partial<CounterpartDraft> }
  | { type: 'markSplit'; id: string; on: boolean }
  | { type: 'split'; id: string; patch: Partial<SplitDraft> }
  | { type: 'splitSelected'; with: SplitWith }
  | { type: 'queued'; jobId: string }
  | { type: 'done'; result: BulkCreateResponse['data'] }
  | { type: 'back' }
  | { type: 'reset'; accountId?: string };

const initial = (accountId = ''): State => ({
  step: ImportStep.Upload,
  accountId,
  rows: [],
  edits: {},
  selected: new Set(),
  choices: {},
  transfers: {},
  splits: {},
  importJobId: null,
  result: null,
});

const patchRow = (s: State, id: string, patch: RowEdit): RowEdits => ({
  ...s.edits,
  [id]: { ...s.edits[id], ...patch },
});

/** The row's category as the user sees it: an edit wins, also when it cleared the category. */
const categoryOf = (s: State, id: string) =>
  s.edits[id] && 'category_id' in s.edits[id]
    ? s.edits[id].category_id
    : s.rows.find((r) => r.temp_id === id)?.category_id;

/** The row's amount as the user sees it. */
const amountOf = (s: State, id: string) =>
  s.edits[id]?.amount ?? s.rows.find((r) => r.temp_id === id)?.amount ?? '';

const without = <T>(map: Readonly<Record<string, T>>, id: string): Record<string, T> => {
  const next = { ...map };
  delete next[id];
  return next;
};

/** A row is a transfer or a split, never both: marking it as one drops the other. */
function markSplit(s: State, id: string, on: boolean): State {
  if (!on) return { ...s, splits: without(s.splits, id) };
  // One person to pick, with the share they get if nobody else is added.
  const draft = equalDraft(amountOf(s, id), { groupId: '', personIds: [''] });
  return { ...markTransfer(s, id, false), splits: { ...s.splits, [id]: draft } };
}

/** The same people on every ticked row, each row divided by itself. Transfers stay as they are. */
function splitSelected(s: State, who: SplitWith): State {
  const splits = { ...s.splits };
  for (const id of s.selected) if (!s.transfers[id]) splits[id] = equalDraft(amountOf(s, id), who);
  return { ...s, splits };
}

/** Shares that were divided equally follow the row's amount. */
const followEdit = (s: State, id: string, amount: string | undefined): RowSplits =>
  amount !== undefined && s.splits[id]
    ? { ...s.splits, [id]: followAmount(s.splits[id], amount) }
    : s.splits;

function markTransfer(s: State, id: string, on: boolean, categoryId?: string): State {
  const current = categoryOf(s, id);
  if (on) {
    // Same default as the transfer form. A category the user picked stays.
    const fill = current ? undefined : categoryId;
    return {
      ...s,
      transfers: { ...s.transfers, [id]: { ...emptyCounterpart, filledCategory: fill } },
      splits: without(s.splits, id),
      edits: fill ? patchRow(s, id, { category_id: fill }) : s.edits,
    };
  }
  const { [id]: gone, ...transfers } = s.transfers;
  const undo = gone?.filledCategory && gone.filledCategory === current;
  return {
    ...s,
    transfers,
    edits: undo ? patchRow(s, id, { category_id: undefined }) : s.edits,
  };
}

const patchCounterpart = (s: State, id: string, patch: Partial<CounterpartDraft>): RowTransfers =>
  s.transfers[id] ? { ...s.transfers, [id]: { ...s.transfers[id], ...patch } } : s.transfers;

/** Rows that turn out to be money in, or out again, and whether they look like duplicates now. */
function setDirection(
  s: State,
  to: Direction,
  checked: ReadonlyMap<string, ParsedTransaction>
): State {
  const selected = new Set(s.selected);
  let next = s;
  const rows = s.rows.map((r) => {
    const now = checked.get(r.temp_id);
    if (!now) return r;
    const patch = { amount: asDirection(amountOf(s, r.temp_id), to) };
    next = reducer(next, { type: 'edit', id: r.temp_id, patch });
    const { is_potential_duplicate, duplicate_match } = now;
    // A tick the user set stays, unless the reason for it changed.
    if (is_potential_duplicate && !r.is_potential_duplicate) selected.delete(r.temp_id);
    if (!is_potential_duplicate && r.is_potential_duplicate && r.is_valid) selected.add(r.temp_id);
    return { ...r, is_potential_duplicate, duplicate_match };
  });
  return { ...next, rows, selected };
}

function reducer(s: State, a: Action): State {
  switch (a.type) {
    case 'account':
      return { ...s, accountId: a.accountId };
    case 'load':
      return {
        ...initial(a.accountId),
        step: ImportStep.Preview,
        rows: a.rows,
        selected: defaultSelection(a.rows),
        syncJobId: a.syncJobId,
        statement: a.statement,
        leftOut: a.leftOut,
        oneWay: a.oneWay,
      };
    case 'direction':
      return setDirection(s, a.to, a.checked);
    case 'edit':
      return {
        ...s,
        edits: patchRow(s, a.id, a.patch),
        // The suggestions depend on the amount and date, so a pick made from the old ones goes.
        transfers:
          'amount' in a.patch || 'date' in a.patch
            ? patchCounterpart(s, a.id, { candidateId: null, nothingToLink: false })
            : s.transfers,
        splits: followEdit(s, a.id, a.patch.amount),
      };
    case 'editSelected':
      return { ...s, edits: editSelected(s.edits, s.selected, a.patch) };
    case 'toggle': {
      const next = new Set(s.selected);
      if (a.on) next.add(a.id);
      else next.delete(a.id);
      return { ...s, selected: next };
    }
    case 'toggleAll':
      return { ...s, selected: toggleAllRows(s.rows, s.selected, a.on) };
    case 'choose': {
      const selected = new Set(s.selected);
      if (a.choice.action === MatchAction.New) selected.add(a.id);
      else selected.delete(a.id);
      return { ...s, selected, choices: { ...s.choices, [a.id]: a.choice } };
    }
    case 'markTransfer':
      return markTransfer(s, a.id, a.on, a.categoryId);
    case 'counterpart':
      return { ...s, transfers: patchCounterpart(s, a.id, a.patch) };
    case 'markSplit':
      return markSplit(s, a.id, a.on);
    case 'split':
      return s.splits[a.id]
        ? { ...s, splits: { ...s.splits, [a.id]: { ...s.splits[a.id], ...a.patch } } }
        : s;
    case 'splitSelected':
      return splitSelected(s, a.with);
    case 'queued':
      return { ...s, step: ImportStep.Importing, importJobId: a.jobId };
    case 'done':
      return { ...s, step: ImportStep.Done, result: a.result };
    case 'back':
      return { ...initial(s.accountId) };
    case 'reset':
      return initial(a.accountId ?? '');
  }
}

const start = ({ accountId, preload }: { accountId: string; preload?: ImportPreload }): State =>
  preload ? reducer(initial(), { type: 'load', ...preload }) : initial(accountId);

export function useImport(defaultAccountId = '', preload?: ImportPreload) {
  const qc = useQueryClient();
  const [state, dispatch] = useReducer(reducer, { accountId: defaultAccountId, preload }, start);

  const view = useMemo(() => applyEdits(state.rows, state.edits), [state.rows, state.edits]);
  const links = useImportLinks({
    accountId: state.accountId,
    rows: view,
    selected: state.selected,
    splits: state.splits,
  });
  const linkProblems = useMemo(() => sharedPicks(view, links.parts), [view, links.parts]);

  const parse = useMutation({
    mutationFn: async ({ source, accountId }: { source: ImportSource; accountId: string }) => {
      const res = await (source instanceof File
        ? parseCSV(source, accountId)
        : checkStatementRows(source, accountId));
      if (!res.success || !res.data)
        throw new Error(res.errors?.join(', ') || 'The file could not be read.');
      return res.data;
    },
    onSuccess: (data, { source, accountId }) =>
      dispatch({
        type: 'load',
        rows: data.transactions,
        accountId,
        statement: 'totals' in source ? source : undefined,
        ...('leftOut' in source && {
          leftOut: source.leftOut,
          oneWay: source.oneWay ? { plain: source.oneWay, currency: source.currency } : undefined,
        }),
      }),
  });

  /** Count rows as money in or out. They are checked again: duplicates go by the signed amount. */
  const direction = useMutation({
    mutationFn: async ({ ids, to }: { ids: readonly string[]; to: Direction }) => {
      if (!state.oneWay) return;
      const rows = view.filter((r) => ids.includes(r.temp_id));
      const res = await checkStatementRows(
        {
          currency: state.oneWay.currency,
          rows: rows.map((r) => ({
            date: localDay(r.date),
            title: r.title,
            amount: asDirection(r.amount, to),
          })),
        },
        state.accountId
      );
      const answer = res.data?.transactions;
      if (!res.success || answer?.length !== rows.length)
        throw new Error(res.errors?.join(', ') || 'The rows could not be checked.');
      const checked = new Map(rows.map((r, i) => [r.temp_id, answer[i]]));
      dispatch({ type: 'direction', to, checked });
    },
  });

  const queued = ({ job_id }: { job_id: string }) => {
    trackBankImport(job_id);
    dispatch({ type: 'queued', jobId: job_id });
  };

  const commit = useMutation({
    mutationFn: async () => {
      const { accountId, rows, edits, selected, choices, transfers, splits, syncJobId } = state;
      const extras = { transfers, splits, links: links.inputs };
      if (syncJobId) {
        const request = buildBankImport(rows, edits, selected, choices, extras);
        queued(await startBankImport(syncJobId, request));
        return;
      }
      const res = await bulkCreateTransactions(
        buildBulkRequest(accountId, rows, edits, selected, extras)
      );
      if (!res.success || !res.data) throw new Error('The import did not complete.');
      dispatch({ type: 'done', result: res.data });
      invalidateAfterWrite(qc);
      toast.success('Import complete', {
        description: `${res.data.created} imported, ${res.data.failed} failed.`,
      });
    },
    onError: (e) => {
      const sent = state.rows.filter((r) => state.selected.has(r.temp_id)).map((r) => r.temp_id);
      links.adopt(toApiError(e).changedLinks, sent);
    },
  });

  /** Import again what the bank import did not get through. */
  const retry = useMutation({ mutationFn: retryBankImport, onSuccess: queued });

  const job = useBankImportJob(state.importJobId);
  const step =
    state.step === ImportStep.Importing && isFinished(job.data) ? ImportStep.Done : state.step;

  const summary = useMemo(
    () => importSummary(view, state.selected, state.transfers),
    [view, state.selected, state.transfers]
  );
  const transfers = useMemo(
    () => transferCounts(state.selected, state.transfers),
    [state.selected, state.transfers]
  );

  const splits = useMemo(
    () => splitTotals(view, state.selected, state.splits),
    [view, state.selected, state.splits]
  );

  const setSplit = useCallback(
    (id: string, patch: Partial<SplitDraft>) => dispatch({ type: 'split', id, patch }),
    []
  );
  const setCounterpart = useCallback(
    (id: string, patch: Partial<CounterpartDraft>) => dispatch({ type: 'counterpart', id, patch }),
    []
  );

  const reset = useCallback(
    (accountId?: string) => {
      parse.reset();
      direction.reset();
      commit.reset();
      dispatch({ type: 'reset', accountId });
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    []
  );

  return {
    state,
    step,
    /** The bank import being followed. */
    job: job.data,
    rows: view,
    summary,
    transfers,
    splits,
    links: { ...links, problems: linkProblems },
    parse,
    direction,
    commit,
    retry,
    setAccount: (accountId: string) => dispatch({ type: 'account', accountId }),
    edit: (id: string, patch: RowEdit) => dispatch({ type: 'edit', id, patch }),
    /** Lay one patch over every ticked row. */
    editSelected: (patch: RowEdit) => dispatch({ type: 'editSelected', patch }),
    toggle: (id: string, on: boolean) => dispatch({ type: 'toggle', id, on }),
    toggleAll: (on: boolean) => dispatch({ type: 'toggleAll', on }),
    choose: (id: string, choice: RowChoice) => dispatch({ type: 'choose', id, choice }),
    /** `categoryId` is given to the row when it has no category yet. */
    markTransfer: (id: string, on: boolean, categoryId?: string) =>
      dispatch({ type: 'markTransfer', id, on, categoryId }),
    setCounterpart,
    markSplit: (id: string, on: boolean) => dispatch({ type: 'markSplit', id, on }),
    setSplit,
    splitSelected: (who: SplitWith) => dispatch({ type: 'splitSelected', with: who }),
    back: () => {
      parse.reset();
      direction.reset();
      dispatch({ type: 'back' });
    },
    reset,
  };
}

export type ImportApi = ReturnType<typeof useImport>;
