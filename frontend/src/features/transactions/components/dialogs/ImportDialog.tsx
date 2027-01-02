import { CheckCircle2 } from 'lucide-react';
import { Fragment, useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { Link } from 'react-router-dom';
import { toApiError } from '@/api/client';
import { JobStatus, type CurrencyCode } from '@/api/types';
import { bankImportReport, importProgress, isFinished } from '@/lib/bankImportJobs';
import { usePreferences } from '@/lib/preferences';
import {
  Badge,
  Button,
  buttonClass,
  ButtonVariant,
  Checkbox,
  Combobox,
  ControlSize,
  cx,
  Dialog,
  Field,
  Money,
  Progress,
  SignDisplay,
  Tone,
  type SelectOption,
} from '@/ui';
import {
  BANK_STEPS,
  COLUMN_STEPS,
  FILE_STEPS,
  ImportStep,
  useImport,
  type ImportApi,
  type ImportPreload,
  type ImportSource,
} from '../../hooks/useImport';
import { useCsvReview, type CsvReview } from '../../hooks/useCsvReview';
import { FileAt, useStatementFile, type StatementFile } from '../../hooks/useStatementFile';
import { useSplitSending } from '../../hooks/useSplitSending';
import { useAccounts, useCategories } from '../../hooks/useTxQueries';
import { fromApiDateTime, localDay, toApiDateTime } from '../../lib/datetime';
import {
  hasMatches,
  importLabel,
  importProblems,
  linkedRows,
  MatchAction,
  rowProblem,
} from '../../lib/importModel';
import { accountOptions, categoryOptions, spendingAccounts } from '../../lib/options';
import { UNCATEGORISED_NAME } from '../../lib/parts';
import { FileKind } from '../../lib/statement';
import { AlertKind } from '../alertKind';
import { FormAlert } from '../FormAlert';
import { Uncategorised } from '../Uncategorised';
import { BalanceCheck } from './BalanceCheck';
import { BulkSplit } from './BulkSplit';
import { ImportLinksStatus, RowLinks } from '../links/ImportLinks';
import { LeftOutLines, MatchColumns } from './MatchColumns';
import { MatchIcon, MatchPicker } from './MatchPicker';
import { WhichWay } from './NoDirection';
import { SplitPicker, SplitToggle } from './SplitPicker';
import { StatementFilePicker } from './StatementFile';
import { TransferPicker, TransferToggle } from './TransferPicker';
import styles from './Dialogs.module.css';

export interface ImportDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  accountId?: string;
  /**
   * Rows from elsewhere (a bank sync). Skips the upload step and imports in the background.
   * Mount a fresh dialog per preload.
   */
  preload?: ImportPreload;
  title?: string;
  description?: string;
}

/** Import from a file (upload, review, done) or a bank sync (review, importing, done). */
export function ImportDialog({
  open,
  onOpenChange,
  accountId,
  preload,
  title = 'Import transactions',
  description = 'Add a statement from your bank, check the rows, then import.',
}: ImportDialogProps) {
  const imp = useImport(accountId ?? '', preload);
  const busy = imp.parse.isPending || imp.commit.isPending || imp.retry.isPending;
  const file = useStatementFile(imp.parse.reset);
  const account = useAccounts().data?.find((a) => a.id === imp.state.accountId);
  const csv = useCsvReview(file.csv, account?.currency ?? null);
  const step = csv?.matching && imp.step === ImportStep.Upload ? ImportStep.Columns : imp.step;
  const matches = !!csv && (csv.matching || csv.unmatched);
  const steps = preload ? BANK_STEPS : matches ? COLUMN_STEPS : FILE_STEPS;
  const stepIndex = steps.findIndex((s) => s.step === step);
  const top = useRef<HTMLOListElement>(null);
  // The next step starts at its top, however far down the last one was scrolled.
  useEffect(() => {
    top.current?.scrollIntoView({ block: 'nearest' });
  }, [step]);
  const other = otherCurrency(file, csv, account);
  const source = other ? undefined : sourceOf(file, csv);
  const review = () => {
    if (!source) return;
    const onSuccess = () => csv && void file.remember(csv.table, csv.picks);
    imp.parse.mutate({ source, accountId: imp.state.accountId }, { onSuccess });
  };
  const links = linkedRows(imp.state.rows, imp.state.choices).size;

  const footer =
    step === ImportStep.Upload ? (
      <>
        <Button onClick={() => onOpenChange(false)} disabled={busy}>
          Cancel
        </Button>
        {matches ? (
          <Button
            variant={ButtonVariant.Primary}
            disabled={!account}
            onClick={() => file.match(true)}
          >
            Match columns
          </Button>
        ) : (
          <ReviewButton imp={imp} ready={!!source && !!account} onClick={review} />
        )}
      </>
    ) : step === ImportStep.Columns ? (
      <>
        <Button onClick={() => file.match(false)} disabled={busy}>
          Back
        </Button>
        <ReviewButton imp={imp} ready={!!source} onClick={review} />
      </>
    ) : step === ImportStep.Preview ? (
      <>
        {preload ? (
          <Button onClick={() => onOpenChange(false)} disabled={busy}>
            Cancel
          </Button>
        ) : (
          <Button onClick={imp.back} disabled={busy}>
            Back
          </Button>
        )}
        <Button
          variant={ButtonVariant.Primary}
          disabled={
            imp.summary.total + links === 0 ||
            imp.direction.isPending ||
            imp.summary.invalid > 0 ||
            imp.transfers.open > 0 ||
            imp.splits.problems.length > 0 ||
            imp.links.problems.length > 0 ||
            imp.links.open > 0 ||
            imp.links.looking
          }
          loading={imp.commit.isPending}
          onClick={() => imp.commit.mutate()}
        >
          {importLabel(imp.summary.total, links)}
        </Button>
      </>
    ) : step === ImportStep.Importing ? (
      <>
        <OpenJob imp={imp} />
        <Button onClick={() => onOpenChange(false)}>Close</Button>
      </>
    ) : (
      <>
        {preload ? (
          <OpenJob imp={imp} />
        ) : (
          <Button
            onClick={() => {
              file.clear();
              imp.reset(imp.state.accountId);
            }}
          >
            Import another
          </Button>
        )}
        <Button variant={ButtonVariant.Primary} onClick={() => onOpenChange(false)}>
          Done
        </Button>
      </>
    );

  return (
    <Dialog
      open={open}
      onOpenChange={(o) => !busy && onOpenChange(o)}
      title={title}
      // It explains the review, so it goes once the rows are sent.
      description={
        step === ImportStep.Importing || step === ImportStep.Done ? undefined : description
      }
      wide={step === ImportStep.Preview || step === ImportStep.Columns}
      footer={footer}
    >
      <ol ref={top} className={styles.steps} aria-label="Import steps">
        {steps.map((s, i) => (
          <li
            key={s.step}
            className={cx(
              styles.step,
              i === stepIndex && styles.stepOn,
              i < stepIndex && styles.stepDone
            )}
            aria-current={i === stepIndex ? 'step' : undefined}
          >
            <b>{String(i + 1).padStart(2, '0')}</b> <span>{s.label}</span>
          </li>
        ))}
      </ol>
      {step === ImportStep.Upload ? (
        <UploadStep imp={imp} file={file} csv={csv}>
          {/* New columns can still turn out to hold another amount. */}
          {other && !matches ? <OtherCurrency {...other} /> : null}
        </UploadStep>
      ) : null}
      {step === ImportStep.Columns && csv ? (
        <div className={styles.form}>
          <MatchColumns csv={csv} currency={String(account?.currency)} onPick={file.pick} />
          {other ? <OtherCurrency {...other} /> : null}
          <ReadError imp={imp} />
        </div>
      ) : null}
      {step === ImportStep.Preview ? <PreviewStep imp={imp} /> : null}
      {step === ImportStep.Importing ? <ImportingStep imp={imp} /> : null}
      {step === ImportStep.Done ? preload ? <BankDone imp={imp} /> : <FileDone imp={imp} /> : null}
    </Dialog>
  );
}

function ReviewButton({
  imp,
  ready,
  onClick,
}: {
  imp: ImportApi;
  ready: boolean;
  onClick: () => void;
}) {
  return (
    <Button
      variant={ButtonVariant.Primary}
      disabled={!ready}
      loading={imp.parse.isPending}
      onClick={onClick}
    >
      Review rows
    </Button>
  );
}

interface CurrencyClash {
  /** What was read: a PDF statement, or the amounts of a CSV. */
  what: string;
  currency: string;
  account: { name: string; currency: CurrencyCode };
}

/** Set when the file's currency isn't the account's, so its rows can't go in there. */
function otherCurrency(
  { statement }: StatementFile,
  csv: CsvReview | null,
  account: CurrencyClash['account'] | undefined
): CurrencyClash | null {
  if (!account) return null;
  if (csv?.reading.foreign)
    return { what: 'The amounts in this file are', currency: csv.reading.foreign, account };
  return statement && account.currency !== statement.currency
    ? { what: 'This statement is', currency: statement.currency, account }
    : null;
}

const an = (currency: string) => (/^[AEI]/.test(currency) ? 'an' : 'a');

const OtherCurrency = ({ what, currency, account }: CurrencyClash) => (
  <FormAlert reveal>
    {what} in {currency}, but {account.name} is {an(account.currency)} {account.currency} account.
    Pick {an(currency)} {currency} account.
  </FormAlert>
);

/** What to review, once the file is read and nothing is left to ask about it. */
function sourceOf(file: StatementFile, csv: CsvReview | null): ImportSource | undefined {
  if (file.at !== FileAt.Ready || file.changing) return undefined;
  if (csv) return csv.source ?? undefined;
  if (file.kind === FileKind.Pdf) return file.statement?.rows.length ? file.statement : undefined;
  return file.file;
}

const ReadError = ({ imp }: { imp: ImportApi }) =>
  imp.parse.isError ? <FormAlert reveal>{toApiError(imp.parse.error).message}</FormAlert> : null;

function UploadStep({
  imp,
  file,
  csv,
  children,
}: {
  imp: ImportApi;
  file: StatementFile;
  csv: CsvReview | null;
  children: ReactNode;
}) {
  const accounts = useAccounts();
  return (
    <div className={styles.form}>
      <Field label="Account" required hint="Rows are imported into this account.">
        <Combobox
          value={imp.state.accountId || null}
          onChange={(v) => imp.setAccount(v ?? '')}
          options={accountOptions(spendingAccounts(accounts.data))}
          placeholder="Pick an account"
          searchPlaceholder="Search accounts"
        />
      </Field>
      <StatementFilePicker file={file} csv={csv} />
      {children}
      <ReadError imp={imp} />
    </div>
  );
}

function PreviewStep({ imp }: { imp: ImportApi }) {
  const { prefs } = usePreferences();
  const accounts = useAccounts();
  const { data: categories } = useCategories();
  const categoryChoices = useMemo(() => categoryOptions(categories), [categories]);
  const account = accounts.data?.find((a) => a.id === imp.state.accountId);
  const currency = account ? String(account.currency) : prefs.default_currency;
  const s = imp.summary;
  const { selected, choices, transfers, splits } = imp.state;
  // One editor at a time, so a list of split rows stays a list.
  const [editing, setEditing] = useState<string | null>(null);
  const table = useRef<HTMLDivElement>(null);
  // Rows with matches are decided one by one, so "select all" is about the others.
  const plain = imp.rows.filter((r) => !hasMatches(r));
  const all = plain.length > 0 && plain.every((r) => selected.has(r.temp_id));
  const some = plain.some((r) => selected.has(r.temp_id));
  const matched = imp.rows.length - plain.length;
  const open = imp.rows.filter((r) => hasMatches(r) && !choices[r.temp_id]).length;
  const dupes = imp.rows.filter((r) => r.is_potential_duplicate).length;
  const pending = imp.rows.filter((r) => r.is_pending).length;
  const leftOut = imp.state.leftOut?.length ?? 0;

  return (
    <div className={styles.form}>
      {imp.state.statement ? (
        <BalanceCheck rows={imp.rows} statement={imp.state.statement} />
      ) : null}
      <WhichWay imp={imp} />
      {leftOut > 0 ? (
        <section aria-label="Lines left out" className={styles.form}>
          <FormAlert kind={AlertKind.Info}>
            {leftOut} {leftOut === 1 ? 'line of the file is' : 'lines of the file are'} not in this
            list.
          </FormAlert>
          <LeftOutLines lines={imp.state.leftOut ?? []} />
        </section>
      ) : null}
      <dl className={`${styles.summary} moc-stagger`} aria-label="Selected rows">
        <div>
          <dt>Rows</dt>
          <dd>
            {s.total} of {imp.rows.length}
          </dd>
        </div>
        <div>
          <dt>Money in</dt>
          <dd>
            <Money amount={s.income} currency={currency} sign={SignDisplay.Never} />
          </dd>
        </div>
        <div>
          <dt>Money out</dt>
          <dd>
            <Money amount={s.expenses} currency={currency} sign={SignDisplay.Never} />
          </dd>
        </div>
        <div>
          <dt>Transfers</dt>
          <dd>{imp.transfers.total}</dd>
        </div>
        {imp.splits.shared > 0 ? (
          <div>
            <dt>Others owe</dt>
            <dd>
              <Money amount={imp.splits.shared} currency={currency} sign={SignDisplay.Never} />
            </dd>
          </div>
        ) : null}
        {imp.splits.repaid > 0 ? (
          <div>
            <dt>Paid back</dt>
            <dd>
              <Money amount={imp.splits.repaid} currency={currency} sign={SignDisplay.Never} />
            </dd>
          </div>
        ) : null}
        {imp.state.syncJobId ? (
          <div>
            <dt>To link</dt>
            <dd>{linkedRows(imp.state.rows, choices).size}</dd>
          </div>
        ) : (
          <div>
            <dt>Duplicates</dt>
            <dd>{s.duplicates}</dd>
          </div>
        )}
      </dl>
      {matched > 0 ? (
        <FormAlert kind={open ? AlertKind.Warn : AlertKind.Info}>
          {open
            ? `${open} ${open === 1 ? 'row looks' : 'rows look'} like a transaction you already have. Link, import or skip each one. Rows without a choice are left out.`
            : 'Every matching row has a choice. Linking keeps your transaction exactly as it is.'}
        </FormAlert>
      ) : null}
      {dupes > 0 ? (
        <FormAlert kind={AlertKind.Warn}>
          {dupes} {dupes === 1 ? 'row looks' : 'rows look'} like a transaction you already have.
          They start unticked.
        </FormAlert>
      ) : null}
      {pending > 0 ? (
        <FormAlert kind={AlertKind.Info}>
          {pending} {pending === 1 ? 'payment is' : 'payments are'} still pending at the bank and{' '}
          {pending === 1 ? 'starts' : 'start'} unticked. The amount can change before it settles.
        </FormAlert>
      ) : null}
      {s.invalid > 0 ? (
        <FormAlert>
          {s.invalid} selected {s.invalid === 1 ? 'row has' : 'rows have'} a problem. Fix or untick
          them to import.
        </FormAlert>
      ) : null}
      <BulkCategory imp={imp} options={categoryChoices} />
      <BulkSplit imp={imp} onApplied={() => setEditing(null)} />
      <ImportLinksStatus imp={imp} table={table} />
      <div className={styles.tableWrap} ref={table}>
        <table className={styles.preview}>
          <thead>
            <tr>
              <th scope="col">
                <Checkbox
                  aria-label="Select all rows"
                  checked={all ? true : some ? 'indeterminate' : false}
                  disabled={plain.length === 0}
                  onCheckedChange={(v) => imp.toggleAll(v === true)}
                />
              </th>
              <th scope="col">Date</th>
              <th scope="col">Title</th>
              <th scope="col">Category</th>
              <th scope="col" className={styles.num}>
                Amount
              </th>
              <th scope="col">Status</th>
              <th scope="col">Mark as</th>
            </tr>
          </thead>
          <tbody>
            {imp.rows.map((r, i) => {
              const on = selected.has(r.temp_id);
              const choice = choices[r.temp_id];
              const ask = hasMatches(r);
              // A linked row creates nothing, so there is nothing to edit on it.
              const linked = choice?.action === MatchAction.Link;
              const moving = on && !!transfers[r.temp_id];
              const shared = on && !!splits[r.temp_id];
              const off = ask ? choice?.action === MatchAction.Skip : !on;
              const problem =
                rowProblem(r) ??
                (r.is_valid ? null : (r.validation_errors?.join(', ') ?? 'Invalid row'));
              const n = i + 1;
              return (
                <Fragment key={r.temp_id}>
                  <tr
                    className={cx(
                      off && styles.rowOff,
                      on && problem && styles.rowBad,
                      (ask || moving || shared) && styles.rowAsk
                    )}
                  >
                    <td>
                      {ask ? (
                        <MatchIcon choice={choice} />
                      ) : (
                        <Checkbox
                          aria-label={`Import row ${n}`}
                          checked={on}
                          onCheckedChange={(v) => imp.toggle(r.temp_id, v === true)}
                        />
                      )}
                    </td>
                    <td>
                      <input
                        type="date"
                        aria-label={`Date, row ${n}`}
                        value={localDay(r.date)}
                        disabled={linked}
                        onChange={(e) =>
                          e.target.value &&
                          imp.edit(r.temp_id, {
                            date: toApiDateTime(e.target.value, fromApiDateTime(r.date).time),
                          })
                        }
                      />
                    </td>
                    <td>
                      <input
                        aria-label={`Title, row ${n}`}
                        value={r.title}
                        disabled={linked}
                        aria-invalid={!r.title.trim() || undefined}
                        onChange={(e) => imp.edit(r.temp_id, { title: e.target.value })}
                      />
                      {on && problem ? <span className={styles.problem}>{problem}</span> : null}
                    </td>
                    <td className={styles.category}>
                      <Combobox
                        aria-label={`Category, row ${n}`}
                        value={r.category_id ?? null}
                        onChange={(v) => imp.edit(r.temp_id, { category_id: v ?? undefined })}
                        options={categoryChoices}
                        // Only a row that will become a transaction of its own needs one.
                        placeholder={on && !moving ? <Uncategorised /> : UNCATEGORISED_NAME}
                        searchPlaceholder="Search categories"
                        clearable
                        disabled={linked}
                      />
                    </td>
                    <td className={styles.num}>
                      <input
                        aria-label={`Amount, row ${n}`}
                        inputMode="decimal"
                        value={r.amount}
                        disabled={linked}
                        className={styles.num}
                        aria-invalid={!Number.isFinite(Number(r.amount)) || undefined}
                        onChange={(e) => imp.edit(r.temp_id, { amount: e.target.value })}
                      />
                    </td>
                    <td>
                      <span className={styles.badges}>
                        {Number(r.amount) > 0 ? (
                          <Badge tone={Tone.Pos}>In</Badge>
                        ) : (
                          <Badge>Out</Badge>
                        )}
                        {r.is_pending ? <Badge tone={Tone.Warn}>Pending</Badge> : null}
                        {r.is_potential_duplicate ? (
                          <Badge tone={Tone.Warn}>
                            Duplicate
                            {r.duplicate_match
                              ? ` ${r.duplicate_match.confidence.toLowerCase()}`
                              : ''}
                          </Badge>
                        ) : null}
                        {r.original_currency ? <Badge>{r.original_currency}</Badge> : null}
                      </span>
                    </td>
                    <td>
                      <span className={styles.marks}>
                        <TransferToggle imp={imp} row={r} n={n} />
                        <SplitToggle imp={imp} row={r} n={n} onOpen={() => setEditing(r.temp_id)} />
                      </span>
                    </td>
                  </tr>
                  {ask ? (
                    <tr className={cx(styles.matchRow, (moving || shared) && styles.rowAsk)}>
                      <td colSpan={7}>
                        <MatchPicker imp={imp} row={r} n={n} currency={currency} />
                      </td>
                    </tr>
                  ) : null}
                  {moving ? (
                    <tr className={styles.transferRow}>
                      <td colSpan={7}>
                        <TransferPicker imp={imp} row={r} n={n} />
                      </td>
                    </tr>
                  ) : null}
                  {shared ? (
                    <tr className={styles.transferRow}>
                      <td colSpan={7}>
                        <SplitPicker
                          imp={imp}
                          row={r}
                          n={n}
                          currency={currency}
                          open={editing === r.temp_id}
                          onToggle={() => setEditing(editing === r.temp_id ? null : r.temp_id)}
                        />
                        <RowLinks imp={imp} id={r.temp_id} currency={currency} />
                      </td>
                    </tr>
                  ) : null}
                </Fragment>
              );
            })}
          </tbody>
        </table>
      </div>
      <p className={cx(styles.hint, styles.importStatus)} role="status">
        {imp.transfers.open
          ? `${imp.transfers.open} ${imp.transfers.open === 1 ? 'transfer is' : 'transfers are'} not finished. Pick the other account, then link a transaction or create one.`
          : (splitStatus([...imp.splits.problems, ...imp.links.problems]) ?? linkStatus(imp.links))}
      </p>
      {imp.commit.isError && !toApiError(imp.commit.error).isDeclined ? (
        <FormAlert>{toApiError(imp.commit.error).message}</FormAlert>
      ) : null}
    </div>
  );
}

/** Why the import has to wait for the questions about Splitwise and SplitPro. */
function linkStatus({ open, looking }: ImportApi['links']): string | null {
  if (looking) return 'Looking for the same splits on your split provider.';
  if (open) return 'Pick what to do with each split, then import.';
  return null;
}

/** The first row whose split can't be imported, by name, and how many more there are. */
function splitStatus([first, ...more]: ImportApi['splits']['problems']): string | null {
  if (!first) return null;
  const others = more.length
    ? ` ${more.length} more ${more.length === 1 ? 'split needs' : 'splits need'} a look.`
    : '';
  return `Row ${first.n}, ${first.title}: ${first.reason}.${others}`;
}

/** Sets one category on every ticked row, and says what it did. */
function BulkCategory({ imp, options }: { imp: ImportApi; options: SelectOption[] }) {
  const [done, setDone] = useState('');
  const count = imp.summary.total;
  const apply = (id: string | null) => {
    imp.editSelected({ category_id: id ?? undefined });
    const name = options.find((o) => o.value === id)?.label;
    const rows = `${count} ${count === 1 ? 'row' : 'rows'}`;
    setDone(name ? `${name} set on ${rows}.` : `Category cleared on ${rows}.`);
  };
  return (
    <div className={styles.bulk}>
      <Field label="Set category for selected rows" plain>
        <Combobox
          value={null}
          onChange={apply}
          options={options}
          placeholder={count ? 'Pick a category' : 'Tick rows first'}
          searchPlaceholder="Search categories"
          clearable
          disabled={count === 0}
        />
      </Field>
      <p className={styles.hint} role="status">
        {done}
      </p>
    </div>
  );
}

function OpenJob({ imp }: { imp: ImportApi }) {
  return (
    <Link
      to={`/jobs/bank-import/${imp.state.importJobId}`}
      className={buttonClass(ButtonVariant.Ghost, ControlSize.Md)}
    >
      Open job
    </Link>
  );
}

/** A bank import that is queued or running. It goes on without this dialog. */
function ImportingStep({ imp }: { imp: ImportApi }) {
  const s = bankImportReport(imp.job)?.summary;
  return (
    <div className={styles.form}>
      <div className={styles.importing}>
        <Progress label="Import progress" value={s?.processed} max={s?.total} />
        <p className={styles.importingText}>
          <span role="status">{s ? 'Importing' : 'Waiting to start'}</span>
          {s ? <span>{importProgress(s)}</span> : null}
        </p>
      </div>
      <p className={styles.hint}>
        You can close this. The import carries on, and you get a message when it is finished.
      </p>
    </div>
  );
}

const transfersPart = (n: number) => (n ? `, ${n} as ${n === 1 ? 'a transfer' : 'transfers'}` : '');

function FileDone({ imp }: { imp: ImportApi }) {
  const r = imp.state.result;
  if (!r) return null;
  return (
    <div className={styles.form}>
      <FormAlert kind={r.failed ? AlertKind.Warn : AlertKind.Info}>
        {r.created} {r.created === 1 ? 'transaction' : 'transactions'} imported
        {transfersPart(r.transfers)}
        {r.failed ? `, ${r.failed} failed.` : '.'}
      </FormAlert>
      {r.split_sync_job_id ? (
        <SplitsSending jobId={r.split_sync_job_id} />
      ) : r.failed ? null : (
        <AllThrough />
      )}
    </div>
  );
}

/** The imported splits on their way to the split providers. It goes on without this dialog. */
function SplitsSending({ jobId }: { jobId: string }) {
  const { job, sent, failed } = useSplitSending(jobId);
  if (job && !failed && job.status === JobStatus.COMPLETED) return <AllThrough />;
  const link = <Link to={`/jobs/sync/${jobId}`}>Open the job</Link>;
  if (!isFinished(job))
    return (
      <p className={styles.hint} role="status">
        Sending the splits to your split provider. You can close this. {link}
      </p>
    );
  return (
    <FormAlert kind={AlertKind.Warn}>
      {sent} {sent === 1 ? 'split was' : 'splits were'} sent, {failed}{' '}
      {failed === 1 ? 'was' : 'were'} not. The transactions are imported either way. {link} to see
      why.
    </FormAlert>
  );
}

const AllThrough = () => (
  <p className={cx(styles.hint, styles.through)}>
    <CheckCircle2 aria-hidden size={14} /> Everything went through. The ledger is up to date.
  </p>
);

/** Problems listed here; the job page has them all. */
const MAX_PROBLEMS = 10;

function BankDone({ imp }: { imp: ImportApi }) {
  const report = bankImportReport(imp.job);
  const s = report?.summary;
  const stopped = imp.job?.status === JobStatus.FAILED;
  const problems = report ? importProblems(report, imp.rows) : [];
  const more = problems.length - MAX_PROBLEMS;
  return (
    <div className={styles.form}>
      {stopped ? (
        <FormAlert>
          {s?.processed ? `The import stopped after ${importProgress(s)}. ` : ''}
          {imp.job?.error}
        </FormAlert>
      ) : null}
      {s && (s.processed || !stopped) ? (
        <FormAlert kind={problems.length ? AlertKind.Warn : AlertKind.Info}>
          {s.created} {s.created === 1 ? 'transaction' : 'transactions'} imported
          {transfersPart(s.transfers)}
          {s.linked ? `, ${s.linked} linked to transactions you already had` : ''}
          {s.skipped ? `, ${s.skipped} skipped` : ''}
          {s.failed ? `, ${s.failed} failed` : ''}.
        </FormAlert>
      ) : null}
      {problems.length ? (
        <ul className={styles.hint}>
          {problems.slice(0, MAX_PROBLEMS).map((p, i) => (
            <li key={`${p.id}-${i}`}>
              {p.name}: {p.reason}
            </li>
          ))}
          {more > 0 ? <li>And {more} more. Open the job to see every row.</li> : null}
        </ul>
      ) : stopped ? null : (
        <AllThrough />
      )}
      {stopped || s?.failed ? (
        <div className={styles.importRetry}>
          <p className={styles.hint}>
            Nothing changed for {stopped ? 'the rows that are left' : 'the failed rows'}. Try them
            again, or open the review again to change them.
          </p>
          <Button
            size={ControlSize.Sm}
            loading={imp.retry.isPending}
            onClick={() => imp.state.importJobId && imp.retry.mutate(imp.state.importJobId)}
          >
            Try again
          </Button>
        </div>
      ) : null}
      {imp.retry.isError ? <FormAlert>{toApiError(imp.retry.error).message}</FormAlert> : null}
    </div>
  );
}
