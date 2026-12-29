/** Import state machine: upload, preview (edit and pick rows), done. */
import { useMutation, useQueryClient } from '@tanstack/react-query';
import { useCallback, useMemo, useReducer } from 'react';
import { keys } from '@/api/keys';
import { bulkCreateTransactions, parseCSV } from '@/api/statementImport';
import type { BankSyncMetadata, BulkCreateResponse, ParsedTransaction } from '@/api/types';
import { toast } from '@/ui';
import {
  applyEdits,
  buildBulkRequest,
  defaultSelection,
  editSelected,
  importSummary,
  MatchAction,
  skippedCount,
  toggleAllRows,
  transferCounts,
  type RowChoice,
  type RowChoices,
  type RowEdit,
  type RowEdits,
  type RowTransfers,
} from '../lib/importModel';
import { emptyCounterpart, type CounterpartDraft } from '../forms/transferForm';
import { invalidateAfterWrite } from './useTxMutations';

export enum ImportStep {
  Upload = 'upload',
  Preview = 'preview',
  Done = 'done',
}

export const IMPORT_STEPS = [
  { step: ImportStep.Upload, label: 'Upload' },
  { step: ImportStep.Preview, label: 'Review' },
  { step: ImportStep.Done, label: 'Done' },
] as const;

interface State {
  step: ImportStep;
  accountId: string;
  rows: ParsedTransaction[];
  edits: RowEdits;
  /** Rows that will be created. Linked rows are never in here. */
  selected: ReadonlySet<string>;
  choices: RowChoices;
  transfers: RowTransfers;
  metadata?: BankSyncMetadata;
  result: BulkCreateResponse['data'] | null;
}

type Action =
  | { type: 'account'; accountId: string }
  | { type: 'load'; rows: ParsedTransaction[]; accountId: string; metadata?: BankSyncMetadata }
  | { type: 'edit'; id: string; patch: RowEdit }
  | { type: 'editSelected'; patch: RowEdit }
  | { type: 'toggle'; id: string; on: boolean }
  | { type: 'toggleAll'; on: boolean }
  | { type: 'choose'; id: string; choice: RowChoice }
  | { type: 'markTransfer'; id: string; on: boolean; categoryId?: string }
  | { type: 'counterpart'; id: string; patch: Partial<CounterpartDraft> }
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

function markTransfer(s: State, id: string, on: boolean, categoryId?: string): State {
  const current = categoryOf(s, id);
  if (on) {
    // Same default as the transfer form. A category the user picked stays.
    const fill = current ? undefined : categoryId;
    return {
      ...s,
      transfers: { ...s.transfers, [id]: { ...emptyCounterpart, filledCategory: fill } },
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
        metadata: a.metadata,
      };
    case 'edit':
      return {
        ...s,
        edits: patchRow(s, a.id, a.patch),
        // The suggestions depend on the amount and date, so a pick made from the old ones goes.
        transfers:
          'amount' in a.patch || 'date' in a.patch
            ? patchCounterpart(s, a.id, { candidateId: null, nothingToLink: false })
            : s.transfers,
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
    case 'done':
      return { ...s, step: ImportStep.Done, result: a.result };
    case 'back':
      return { ...initial(s.accountId) };
    case 'reset':
      return initial(a.accountId ?? '');
  }
}

/** Rows handed in by another feature (a bank sync), skipping the upload step. */
export interface ImportPreload {
  rows: ParsedTransaction[];
  accountId: string;
  metadata?: BankSyncMetadata;
}

const start = ({ accountId, preload }: { accountId: string; preload?: ImportPreload }): State =>
  preload ? reducer(initial(), { type: 'load', ...preload }) : initial(accountId);

export function useImport(defaultAccountId = '', preload?: ImportPreload) {
  const qc = useQueryClient();
  const [state, dispatch] = useReducer(reducer, { accountId: defaultAccountId, preload }, start);

  const parse = useMutation({
    mutationFn: async ({ file, accountId }: { file: File; accountId: string }) => {
      const res = await parseCSV(file, accountId);
      if (!res.success || !res.data)
        throw new Error(res.errors?.join(', ') || 'The file could not be read.');
      return res.data;
    },
    onSuccess: (data, { accountId }) =>
      dispatch({ type: 'load', rows: data.transactions, accountId }),
  });

  const commit = useMutation({
    mutationFn: async () => {
      const res = await bulkCreateTransactions(
        buildBulkRequest(
          state.accountId,
          state.rows,
          state.edits,
          state.selected,
          state.metadata,
          state.choices,
          state.transfers
        )
      );
      if (!res.success || !res.data) throw new Error('The import did not complete.');
      return res.data;
    },
    onSuccess: (data) => {
      dispatch({ type: 'done', result: data });
      invalidateAfterWrite(qc);
      if (state.metadata) {
        void qc.invalidateQueries({ queryKey: keys.bankProviders });
        // The bank sync report re-checks which rows are imported.
        void qc.invalidateQueries({ queryKey: keys.jobs.all });
      }
      const refused = data.link_errors?.length ?? 0;
      const skipped = skippedCount(data);
      const skippedPart = skipped ? `, ${skipped} skipped` : '';
      toast.success('Import complete', {
        description:
          data.linked || refused
            ? `${data.created} imported, ${data.linked} linked${skippedPart}, ${data.failed + refused} failed.`
            : `${data.created} imported${skippedPart}, ${data.failed} failed.`,
      });
    },
  });

  const view = useMemo(() => applyEdits(state.rows, state.edits), [state.rows, state.edits]);
  const summary = useMemo(
    () => importSummary(view, state.selected, state.transfers),
    [view, state.selected, state.transfers]
  );
  const transfers = useMemo(
    () => transferCounts(state.selected, state.transfers),
    [state.selected, state.transfers]
  );

  const setCounterpart = useCallback(
    (id: string, patch: Partial<CounterpartDraft>) => dispatch({ type: 'counterpart', id, patch }),
    []
  );

  const reset = useCallback(
    (accountId?: string) => {
      parse.reset();
      commit.reset();
      dispatch({ type: 'reset', accountId });
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    []
  );

  return {
    state,
    rows: view,
    summary,
    transfers,
    parse,
    commit,
    setAccount: (accountId: string) => dispatch({ type: 'account', accountId }),
    load: (rows: ParsedTransaction[], accountId: string, metadata?: BankSyncMetadata) =>
      dispatch({ type: 'load', rows, accountId, metadata }),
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
    back: () => {
      parse.reset();
      dispatch({ type: 'back' });
    },
    reset,
  };
}

export type ImportApi = ReturnType<typeof useImport>;
