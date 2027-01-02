/** Picking the file to import, and one card that says how MOC reads it (#444, #446). */
import { FileSpreadsheet, FileText, FileUp, LoaderCircle, Lock, X } from 'lucide-react';
import { useState, type DragEvent, type ReactNode } from 'react';
import { Direction, StatementProblemCode, type Statement } from '@/api/types';
import { DateStyle } from '@/lib/format';
import { usePreferences } from '@/lib/preferences';
import { Button, ButtonVariant, ControlSize, cx, Field, IconButton, Input, Select } from '@/ui';
import { FileAt, type StatementFile } from '../../hooks/useStatementFile';
import type { CsvReview } from '../../hooks/useCsvReview';
import { AmountShape, saysDirection } from '../../lib/csvColumns';
import {
  BANK_NAMES,
  BANKS,
  FileKind,
  isAccount,
  SUPPORTED_ACCOUNTS,
  SUPPORTED_CARDS,
} from '../../lib/statement';
import { AlertKind } from '../alertKind';
import { FormAlert } from '../FormAlert';
import dialogs from './Dialogs.module.css';
import styles from './StatementFile.module.css';

export function StatementFilePicker({ file, csv }: { file: StatementFile; csv: CsvReview | null }) {
  if (!file.file) return <DropZone onFile={file.choose} />;
  const Icon = file.kind === FileKind.Csv ? FileSpreadsheet : FileText;
  return (
    <section className={styles.card} aria-label="Chosen file">
      <header className={styles.name}>
        <Icon aria-hidden />
        <span>{file.file.name}</span>
        <IconButton label="Remove file" icon={<X />} size={ControlSize.Sm} onClick={file.clear} />
      </header>
      <div aria-live="polite">
        {/* A new key per state, so each one comes in with the card's own motion. */}
        <div className={styles.body} key={`${file.at} ${file.changing}`}>
          <FileBody file={file} csv={csv} />
        </div>
      </div>
    </section>
  );
}

function DropZone({ onFile }: { onFile: (file: File) => void }) {
  const [over, setOver] = useState(false);
  const take = (files: FileList | null) => {
    if (files?.[0]) onFile(files[0]);
  };
  const onDrop = (e: DragEvent) => {
    e.preventDefault();
    setOver(false);
    take(e.dataTransfer.files);
  };
  return (
    <div className={styles.pick}>
      <label
        className={cx(dialogs.drop, over && dialogs.dropActive)}
        onDragOver={(e) => {
          e.preventDefault();
          setOver(true);
        }}
        onDragLeave={() => setOver(false)}
        onDrop={onDrop}
      >
        <FileUp aria-hidden />
        <span>Drop a PDF or CSV here, or choose one</span>
        <span className={dialogs.hint}>Up to 5 MB</span>
        <input
          type="file"
          accept=".pdf,application/pdf,.csv,text/csv"
          aria-label="PDF or CSV file"
          className="sr-only"
          onChange={(e) => take(e.target.files)}
        />
      </label>
      <dl className={styles.formats}>
        <div>
          <dt>PDF</dt>
          <dd>
            Credit card statements from {SUPPORTED_CARDS}. Bank account statements from{' '}
            {SUPPORTED_ACCOUNTS}.
          </dd>
        </div>
        <div>
          <dt>CSV</dt>
          <dd>Any bank. If the columns are new, you match them once.</dd>
        </div>
      </dl>
    </div>
  );
}

function FileBody({ file, csv }: { file: StatementFile; csv: CsvReview | null }) {
  const { at, statement, accounts, recognised, bank } = file;
  if (at === FileAt.Reading)
    return (
      <p className={styles.reading}>
        <LoaderCircle aria-hidden /> Reading the file
      </p>
    );
  if (at === FileAt.Locked) return <Password file={file} />;
  if (at === FileAt.Unread) return <Unread file={file} />;
  if (csv) return <Columns csv={csv} onChange={() => file.match(true)} />;
  if (file.kind === FileKind.Csv)
    return <Found title="CSV file" detail="MOC knows these columns." />;
  if (file.changing)
    return (
      <Field label="Read this file as" required>
        <Select
          value={bank}
          onValueChange={file.readAs}
          options={BANKS.map((value) => ({
            value,
            label: BANK_NAMES[value],
            hint: value === recognised?.bank ? 'Recognised' : undefined,
          }))}
        />
      </Field>
    );
  if (at === FileAt.WrongBank && bank && recognised) {
    const own = BANK_NAMES[recognised.bank];
    return (
      <>
        <FormAlert kind={AlertKind.Warn}>
          No {BANK_NAMES[bank]} rows in this file. It looks like {own}.
        </FormAlert>
        <div className={styles.actions}>
          <Button onClick={() => file.readAs(recognised.bank)}>Use {own}</Button>
          <Button variant={ButtonVariant.Ghost} onClick={file.change}>
            Change
          </Button>
        </div>
      </>
    );
  }
  if (!bank) return null;
  const name = BANK_NAMES[bank];
  const detail = statement ? (
    <Summary statement={statement} />
  ) : (
    `${accounts?.length} accounts in this file. Pick one to import.`
  );
  return (
    <>
      <Found title={name} detail={detail}>
        <Button size={ControlSize.Sm} onClick={file.change} aria-label={`Change, now ${name}`}>
          Change
        </Button>
      </Found>
      {accounts ? (
        <Field
          label="Account in the file"
          required
          hint="One at a time. For another one, import the file again."
        >
          <Select
            value={statement ? String(accounts.indexOf(statement)) : ''}
            onValueChange={(index) => file.pickAccount(Number(index))}
            placeholder="Pick an account"
            options={accounts.map(({ account, rows }, i) => ({
              value: String(i),
              label: account ? `Ending in ${account}` : `Account ${i + 1}`,
              hint: count(rows.length, 'row'),
            }))}
          />
        </Field>
      ) : null}
    </>
  );
}

function Found({
  title,
  detail,
  children,
}: {
  title: string;
  detail: ReactNode;
  children?: ReactNode;
}) {
  return (
    <div className={styles.found}>
      <div>
        <p className={styles.lead}>{title}</p>
        <p className={dialogs.hint}>{detail}</p>
      </div>
      {children}
    </div>
  );
}

const count = (n: number, one: string) => `${n || 'No'} ${n === 1 ? one : `${one}s`}`;

/** Whether the columns of a CSV are known, and which ones MOC uses. */
function Columns({ csv, onChange }: { csv: CsvReview; onChange: () => void }) {
  const { picks, remembered, table, reading } = csv;
  if (csv.unmatched)
    return (
      <Found
        title="New columns"
        detail={`${count(table.lines.length, 'line')}. Next, check which column is which.${table.names ? ' MOC remembers it.' : ''}`}
      />
    );
  const { date, description, amount, direction, moneyOut, moneyIn } = picks;
  const two = picks.shape === AmountShape.Two;
  const used = [date, description, ...(two ? [moneyOut, moneyIn] : [amount, direction])];
  const names = used.flatMap((c) => (c === null ? [] : table.header[c]));
  const plain = picks.plain === Direction.Out ? 'out' : 'in';
  const asks = !two && direction === null && !saysDirection(table, amount);
  const title = picks === remembered ? 'Columns as last time' : 'Columns changed';
  return (
    <Found
      title={title}
      detail={
        <>
          {names.join(', ')}. {asks ? `A plain amount is money ${plain}. ` : null}
          {count(reading.rows.length, 'row')}
          {reading.leftOut.length ? `, ${count(reading.leftOut.length, 'line')} left out` : null}
        </>
      }
    >
      <Button size={ControlSize.Sm} onClick={onChange} aria-label={`Change, now ${title}`}>
        Change
      </Button>
    </Found>
  );
}

/** "Credit card, 19 Nov to 14 Dec 2026. 9 rows", or "Ending in 1234, 1 Dec to ..." */
function Summary({ statement: { bank, account, from, to, rows } }: { statement: Statement }) {
  const { fmt } = usePreferences();
  const end = fmt.date(to, DateStyle.Medium);
  const sameYear = from?.slice(0, 4) === to.slice(0, 4);
  const start = from && fmt.date(from, sameYear ? DateStyle.DayMonth : DateStyle.Medium);
  const what = isAccount(bank) ? account && `Ending in ${account}` : 'Credit card';
  return (
    <>
      {what ? `${what}, ` : null}
      {start ? `${start} to ${end}` : end}.{' '}
      {isAccount(bank) && !rows.length
        ? 'No transactions in this statement.'
        : count(rows.length, 'row')}
    </>
  );
}

function Unread({ file }: { file: StatementFile }) {
  const { problem } = file;
  const unknown =
    problem?.code === StatementProblemCode.NotRecognised ||
    problem?.code === StatementProblemCode.NewLayout;
  return (
    <>
      <p className={styles.lead}>
        {unknown ? 'MOC doesn’t recognise this PDF' : 'MOC can’t read this file'}
      </p>
      <p className={dialogs.hint}>
        {problem?.code === StatementProblemCode.NotRecognised ? null : `${problem?.message} `}
        {unknown
          ? `It reads credit card statements from ${SUPPORTED_CARDS}, and bank account statements from ${SUPPORTED_ACCOUNTS}. Scanned or photographed pages don’t work. If your bank offers a CSV, that works for any bank.`
          : null}
      </p>
      <div>
        <Button onClick={file.clear}>Choose another file</Button>
      </div>
    </>
  );
}

function Password({ file }: { file: StatementFile }) {
  const [password, setPassword] = useState('');
  return (
    <form
      className={styles.unlock}
      onSubmit={(e) => {
        e.preventDefault();
        if (password) file.unlock(password);
      }}
    >
      <p className={styles.lead}>
        <Lock aria-hidden /> This PDF is locked
      </p>
      <Field
        label="Password"
        required
        error={file.wrongPassword ? 'That password didn’t open the file. Try again.' : null}
        hint="Used once to open this file. MOC never stores it."
      >
        {/* Back where the user was typing, after the card showed the file being read. */}
        <Input
          type="password"
          autoComplete="off"
          autoFocus={file.wrongPassword}
          value={password}
          onChange={(e) => setPassword(e.target.value)}
        />
      </Field>
      <div className={styles.actions}>
        <Button type="submit" variant={ButtonVariant.Primary} disabled={!password}>
          Unlock
        </Button>
        <Button onClick={file.clear}>Choose another file</Button>
      </div>
    </form>
  );
}
