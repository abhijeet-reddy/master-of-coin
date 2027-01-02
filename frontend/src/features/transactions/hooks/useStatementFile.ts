/**
 * The file picked in the import dialog, and how MOC reads it. The server reads a PDF; a CSV is
 * read here, except one in the fixed layout, which goes to the server when its rows are reviewed.
 */
import { useEffect, useRef, useState } from 'react';
import { toApiError } from '@/api/client';
import { readStatement } from '@/api/statementImport';
import {
  StatementProblemCode,
  type Statement,
  type StatementBank,
  type StatementProblem,
} from '@/api/types';
import { findLayout, guessColumns, picksOf, type ColumnPicks } from '../lib/csvColumns';
import { decode, isFixedLayout, readTable, type CsvTable } from '../lib/csvTable';
import { FileKind, fileKind, MAX_FILE_BYTES } from '../lib/statement';
import { useCsvLayouts } from './useCsvLayouts';

export enum FileAt {
  None = 'none',
  Reading = 'reading',
  Locked = 'locked',
  Ready = 'ready',
  /** The bank the user chose has no rows in this file. */
  WrongBank = 'wrong-bank',
  /** Nothing to go on with, `problem` says why. */
  Unread = 'unread',
}

/** A CSV of any bank, and which column is which. */
export interface CsvFile {
  table: CsvTable;
  picks: ColumnPicks;
  /** What the user picked the last time a file had these columns. */
  remembered?: ColumnPicks;
  /** The user is at the step that matches the columns. */
  matching: boolean;
}

type Recognised = Required<Pick<FileState, 'bank'>> & Pick<FileState, 'statement' | 'accounts'>;

interface FileState {
  at: FileAt;
  file?: File;
  kind?: FileKind;
  /** The one to import. Left out while the user still has to pick an account. */
  statement?: Statement;
  /** Set when the file holds several accounts. */
  accounts?: Statement[];
  /** Left out for a CSV in the fixed layout. */
  csv?: CsvFile;
  /** What MOC made of it without being told the bank. */
  recognised?: Recognised;
  /** The bank it was last read as. */
  bank?: StatementBank;
  problem?: StatementProblem;
  /** The last password didn't open it. */
  wrongPassword: boolean;
  /** The user is picking another bank. */
  changing: boolean;
}

const EMPTY: FileState = { at: FileAt.None, wrongPassword: false, changing: false };
const OWN_PROBLEM = 'file';

/** Where an answer about the file leaves it. */
function settle(
  s: FileState,
  answer: Awaited<ReturnType<typeof readStatement>>,
  chosen?: StatementBank
): FileState {
  if (!('problem' in answer)) {
    const found =
      'accounts' in answer
        ? { statement: undefined, accounts: answer.accounts, bank: answer.accounts[0].bank }
        : { statement: answer.statement, accounts: undefined, bank: answer.statement.bank };
    return { ...s, ...found, at: FileAt.Ready, recognised: chosen ? s.recognised : found };
  }
  const { problem } = answer;
  switch (problem.code) {
    case StatementProblemCode.Locked:
      return { ...s, at: FileAt.Locked };
    case StatementProblemCode.WrongPassword:
      return { ...s, at: FileAt.Locked, wrongPassword: true };
    case StatementProblemCode.NotThisBank:
      return {
        ...s,
        at: FileAt.WrongBank,
        statement: undefined,
        accounts: undefined,
        bank: chosen,
      };
    default:
      return { ...s, at: FileAt.Unread, problem };
  }
}

/** `onChange` runs when another file is picked or the file is taken away. */
export function useStatementFile(onChange: () => void) {
  const [state, set] = useState<FileState>(EMPTY);
  const layouts = useCsvLayouts();
  const reading = useRef<AbortController>(null);
  /** Only here, and only while its file is: reading it as another bank needs it again. */
  const password = useRef<string>(undefined);

  const stop = () => {
    reading.current?.abort();
    reading.current = null;
  };
  useEffect(() => stop, []);

  const read = async (
    from: FileState,
    answer: (next: FileState, signal: AbortSignal) => Promise<FileState>
  ) => {
    stop();
    const mine = new AbortController();
    reading.current = mine;
    const next = { ...from, at: FileAt.Reading, changing: false, wrongPassword: false };
    set(next);
    let after: FileState;
    try {
      after = await answer(next, mine.signal);
    } catch (e) {
      const problem = { code: OWN_PROBLEM, message: toApiError(e).message };
      after = { ...next, at: FileAt.Unread, problem };
    }
    // Another file, or none, since.
    if (reading.current === mine) set(after);
  };

  const readPdf = (from: FileState, file: File, bank?: StatementBank) =>
    read(from, async (next, signal) =>
      settle(next, await readStatement(file, { password: password.current, bank, signal }), bank)
    );

  const readCsv = (from: FileState, file: File) =>
    read(from, async (next) => {
      const text = decode(await file.arrayBuffer());
      const ready = { ...next, at: FileAt.Ready };
      if (isFixedLayout(text)) return ready;
      const table = readTable(text);
      if (!table) throw new Error('No line in it has both a date and an amount.');
      const layout = findLayout(table, await layouts.load());
      const remembered = layout && picksOf(layout);
      const picks = remembered ?? guessColumns(table);
      return { ...ready, csv: { table, picks, remembered, matching: false } };
    });

  const patchCsv = (patch: Partial<CsvFile>) => {
    onChange();
    set((s) => (s.csv ? { ...s, csv: { ...s.csv, ...patch } } : s));
  };

  const start = () => {
    stop();
    password.current = undefined;
    onChange();
  };

  return {
    ...state,
    choose: (file: File) => {
      start();
      const kind = fileKind(file) ?? undefined;
      const picked = { ...EMPTY, file, kind };
      const refuse = (message: string) =>
        set({ ...picked, at: FileAt.Unread, problem: { code: OWN_PROBLEM, message } });
      if (!kind) refuse('MOC reads PDF and CSV files.');
      else if (file.size > MAX_FILE_BYTES) refuse('It is larger than 5 MB.');
      else if (kind === FileKind.Csv) void readCsv(picked, file);
      else void readPdf(picked, file);
    },
    clear: () => {
      start();
      set(EMPTY);
    },
    unlock: (typed: string) => {
      password.current = typed;
      if (state.file) void readPdf(state, state.file);
    },
    change: () => set({ ...state, changing: true }),
    readAs: (bank: StatementBank) => {
      const { recognised } = state;
      if (recognised?.bank === bank)
        set({ ...state, ...recognised, at: FileAt.Ready, changing: false });
      else if (state.file) void readPdf(state, state.file, bank);
    },
    /** Import this one of the accounts in the file. */
    pickAccount: (index: number) => {
      onChange();
      set((s) => ({ ...s, statement: s.accounts?.[index] }));
    },
    /** Go to the step that matches the columns, or leave it. */
    match: (matching: boolean) => patchCsv({ matching }),
    pick: (picks: Partial<ColumnPicks>) =>
      state.csv && patchCsv({ picks: { ...state.csv.picks, ...picks } }),
    remember: layouts.remember,
  };
}

export type StatementFile = ReturnType<typeof useStatementFile>;
