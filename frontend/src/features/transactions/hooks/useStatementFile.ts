/**
 * The file picked in the import dialog, and how MOC reads it. A PDF is read as soon as it is
 * picked; a CSV when its rows are reviewed.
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
import { FileKind, fileKind, MAX_FILE_BYTES } from '../lib/statement';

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

interface FileState {
  at: FileAt;
  file?: File;
  kind?: FileKind;
  statement?: Statement;
  /** What MOC made of it without being told the bank. */
  recognised?: Statement;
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
  if ('statement' in answer) {
    const { statement } = answer;
    const recognised = chosen ? s.recognised : statement;
    return { ...s, at: FileAt.Ready, statement, recognised, bank: statement.bank };
  }
  const { problem } = answer;
  switch (problem.code) {
    case StatementProblemCode.Locked:
      return { ...s, at: FileAt.Locked };
    case StatementProblemCode.WrongPassword:
      return { ...s, at: FileAt.Locked, wrongPassword: true };
    case StatementProblemCode.NotThisBank:
      return { ...s, at: FileAt.WrongBank, statement: undefined, bank: chosen };
    default:
      return { ...s, at: FileAt.Unread, problem };
  }
}

/** `onChange` runs when another file is picked or the file is taken away. */
export function useStatementFile(onChange: () => void) {
  const [state, set] = useState<FileState>(EMPTY);
  const reading = useRef<AbortController>(null);
  /** Only here, and only while its file is: reading it as another bank needs it again. */
  const password = useRef<string>(undefined);

  const stop = () => {
    reading.current?.abort();
    reading.current = null;
  };
  useEffect(() => stop, []);

  const read = async (from: FileState, file: File, bank?: StatementBank) => {
    stop();
    const mine = new AbortController();
    reading.current = mine;
    const next = { ...from, at: FileAt.Reading, changing: false, wrongPassword: false };
    set(next);
    let after: FileState;
    try {
      const { signal } = mine;
      after = settle(
        next,
        await readStatement(file, { password: password.current, bank, signal }),
        bank
      );
    } catch (e) {
      const problem = { code: OWN_PROBLEM, message: toApiError(e).message };
      after = { ...next, at: FileAt.Unread, problem };
    }
    // Another file, or none, since.
    if (reading.current === mine) set(after);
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
      else if (kind === FileKind.Csv) set({ ...picked, at: FileAt.Ready });
      else void read(picked, file);
    },
    clear: () => {
      start();
      set(EMPTY);
    },
    unlock: (typed: string) => {
      password.current = typed;
      if (state.file) void read(state, state.file);
    },
    change: () => set({ ...state, changing: true }),
    readAs: (bank: StatementBank) => {
      const { recognised } = state;
      if (recognised?.bank === bank)
        set({ ...state, at: FileAt.Ready, statement: recognised, bank, changing: false });
      else if (state.file) void read(state, state.file, bank);
    },
  };
}

export type StatementFile = ReturnType<typeof useStatementFile>;
