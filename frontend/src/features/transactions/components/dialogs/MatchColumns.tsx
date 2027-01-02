/** The step that matches the columns of a CSV, with the rows they give beside it (#445). */
import { ArrowDown } from 'lucide-react';
import { useId } from 'react';
import { DateOrder, Direction } from '@/api/types';
import { DateStyle, formatDate } from '@/lib/format';
import { usePreferences } from '@/lib/preferences';
import { cx, Field, Money, Select, SignDisplay } from '@/ui';
import type { CsvReview } from '../../hooks/useCsvReview';
import {
  AmountShape,
  directionColumn,
  saysDirection,
  type ColumnPicks,
  type LeftOut,
} from '../../lib/csvColumns';
import { readDate } from '../../lib/csvValues';
import { AlertKind } from '../alertKind';
import { FormAlert } from '../FormAlert';
import { Segmented } from '../Segmented';
import { NoDirection } from './NoDirection';
import dialogs from './Dialogs.module.css';
import styles from './MatchColumns.module.css';

interface MatchColumnsProps {
  csv: CsvReview;
  currency: string;
  onPick: (picks: Partial<ColumnPicks>) => void;
}

export function MatchColumns(props: MatchColumnsProps) {
  return (
    <div className={styles.columns}>
      <YourFile csv={props.csv} />
      <Picks {...props} />
      <InMoc csv={props.csv} currency={props.currency} />
    </div>
  );
}

const FIRST_LINES = 3;
const FIRST_ROWS = 4;

/** What each column is used as. */
function rolesOf({ picks }: CsvReview): Map<number | null, string> {
  const two = picks.shape === AmountShape.Two;
  return new Map<number | null, string>([
    ...(two
      ? ([
          [picks.moneyOut, 'Money out'],
          [picks.moneyIn, 'Money in'],
        ] as const)
      : ([
          [picks.direction, 'In or out'],
          [picks.amount, 'Amount'],
        ] as const)),
    [picks.description, 'Description'],
    [picks.date, 'Date'],
  ]);
}

function YourFile({ csv }: { csv: CsvReview }) {
  const { header, lines, skipped, names } = csv.table;
  const title = useId();
  const roles = rolesOf(csv);
  return (
    <section className={styles.raw} aria-labelledby={title}>
      <h3 id={title} className={dialogs.kicker}>
        Your file
      </h3>
      {/* It scrolls sideways, so the keyboard has to reach it. */}
      <div
        className={styles.scroll}
        tabIndex={0}
        role="region"
        aria-label="First rows of your file"
      >
        <table>
          <thead>
            <tr>
              {header.map((name, c) => (
                <th key={c} scope="col" className={cx(roles.has(c) && styles.used)}>
                  <span className={styles.role}>{roles.get(c) ?? '\u00a0'}</span>
                  {name}
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {lines.slice(0, FIRST_LINES).map(({ line, cells }) => (
              <tr key={line}>
                {header.map((_, c) => (
                  <td key={c} className={cx(roles.has(c) && styles.used)}>
                    {cells[c]}
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      {names && skipped ? (
        <p className={dialogs.hint}>
          Skipped {skipped} {skipped === 1 ? 'line' : 'lines'} above the column names.
        </p>
      ) : null}
    </section>
  );
}

function Picks({ csv, onPick }: MatchColumnsProps) {
  const { table, picks: p } = csv;
  const column = (label: string, key: keyof ColumnPicks) => (
    <Field label={label} required>
      <Select
        // Radix shows the placeholder for an empty value, and keeps the last one for undefined.
        value={p[key] === null ? '' : String(p[key])}
        onValueChange={(c) => onPick({ [key]: Number(c) })}
        placeholder="Pick a column"
        options={table.header.map((name, c) => ({
          value: String(c),
          label: name,
          // Some files use a name twice.
          hint: table.header.indexOf(name) !== c ? `Column ${c + 1}` : undefined,
        }))}
      />
    </Field>
  );
  return (
    <div className={styles.picks}>
      {column('Date column', 'date')}
      <WhichDay csv={csv} onOrder={(order) => onPick({ order })} />
      {column('Description column', 'description')}
      <Segmented
        legend="Amounts are in"
        value={p.shape}
        onChange={(shape) => onPick({ shape })}
        options={[
          { value: AmountShape.One, label: 'One column' },
          { value: AmountShape.Two, label: 'In and out' },
        ]}
      />
      {p.shape === AmountShape.Two ? (
        <div className={styles.pair}>
          {column('Money out', 'moneyOut')}
          {column('Money in', 'moneyIn')}
        </div>
      ) : (
        <>
          {column('Amount column', 'amount')}
          <PlainAmount csv={csv} onPick={onPick} />
          <NoDirection reading={csv.reading} />
        </>
      )}
      {p.shape === AmountShape.Two && p.moneyOut !== null && p.moneyOut === p.moneyIn ? (
        <FormAlert>Money out and money in can’t be the same column.</FormAlert>
      ) : null}
    </div>
  );
}

/** Asked only when the dates in the file don't settle it. */
function WhichDay({ csv, onOrder }: { csv: CsvReview; onOrder: (order: DateOrder) => void }) {
  const { options, order, sample } = csv.reading.order;
  if (!options.length) return null;
  const days = options.map((o) => ({ order: o, day: readDate(sample)?.[o] }));
  const oneYear = new Set(days.map(({ day }) => day?.slice(0, 4))).size === 1;
  const words = (day: string) =>
    new Date(`${day}T00:00:00Z`).toLocaleDateString('en-GB', {
      day: 'numeric',
      month: oneYear ? 'long' : 'short',
      year: oneYear ? undefined : 'numeric',
      timeZone: 'UTC',
    });
  return (
    <div className={cx(styles.question, !order && styles.asking)}>
      <Segmented
        legend={`${sample} is`}
        value={order}
        onChange={onOrder}
        options={days.map(({ order: value, day }) => ({
          value,
          label: day ? words(day) : 'Not a date',
        }))}
      />
      {order ? null : (
        <p className={dialogs.hint}>The dates in this file read more than one way, so pick one.</p>
      )}
    </div>
  );
}

const BY_COLUMN = 'column';

/** What an amount with no minus is, unless every amount says it. */
function PlainAmount({ csv, onPick }: Pick<MatchColumnsProps, 'csv' | 'onPick'>) {
  const { table, picks } = csv;
  const beside = directionColumn(table);
  if (saysDirection(table, picks.amount)) return null;
  return (
    <Segmented<Direction | typeof BY_COLUMN>
      legend="A plain amount, with no minus, is"
      value={picks.direction === null ? picks.plain : BY_COLUMN}
      onChange={(v) =>
        onPick(v === BY_COLUMN ? { direction: beside } : { direction: null, plain: v })
      }
      options={[
        { value: Direction.Out, label: 'Money out' },
        { value: Direction.In, label: 'Money in' },
        ...(beside === null
          ? []
          : [{ value: BY_COLUMN, label: `As in ${table.header[beside]}` } as const]),
      ]}
    />
  );
}

function InMoc({ csv, currency }: { csv: CsvReview; currency: string }) {
  const { prefs } = usePreferences();
  const title = useId();
  const { rows, leftOut } = csv.reading;
  const more = rows.length - FIRST_ROWS;
  return (
    <section className={styles.result} aria-labelledby={title}>
      <h3 id={title} className={dialogs.kicker}>
        <ArrowDown aria-hidden /> In MOC
      </h3>
      {rows.length ? (
        <ul>
          {rows.slice(0, FIRST_ROWS).map((r, i) => (
            // New keys bring a changed cell in with its own fade.
            <li key={i}>
              <span key={`d${r.date}`} className={cx(styles.cell, !r.date && styles.missing)}>
                {r.date ? formatDate(r.date, prefs, DateStyle.Medium) : 'Which day?'}
              </span>
              <span key={`t${r.title}`} className={styles.cell}>
                {r.title}
              </span>
              <span key={`a${r.amount}`} className={styles.cell}>
                <Money amount={r.amount} currency={currency} sign={SignDisplay.Always} />
              </span>
            </li>
          ))}
        </ul>
      ) : csv.reading.foreign ? null : (
        <FormAlert kind={AlertKind.Warn}>No line can be read with these columns.</FormAlert>
      )}
      <p className={dialogs.hint} role="status">
        {more > 0 ? `And ${more} more ${more === 1 ? 'row' : 'rows'}. ` : ''}
        {leftOut.length
          ? `${leftOut.length} ${leftOut.length === 1 ? 'line is' : 'lines are'} left out.`
          : ''}
      </p>
      <LeftOutLines lines={leftOut} />
      <p className={dialogs.hint}>
        Amounts with no currency use your account’s, {currency}.
        {csv.table.names ? ' MOC remembers these choices for files with the same columns.' : ''}
      </p>
    </section>
  );
}

const MAX_LINES = 3;

/** The lines of a CSV that give no row, and why, so nothing goes missing unseen. */
export function LeftOutLines({ lines }: { lines: readonly LeftOut[] }) {
  if (!lines.length) return null;
  const list = (some: readonly LeftOut[]) => (
    <ul className={styles.leftOut}>
      {some.map(({ line, text, why }) => (
        <li key={line}>
          <span>
            Line {line} {why}.
          </span>{' '}
          <q>{text}</q>
        </li>
      ))}
    </ul>
  );
  const more = lines.slice(MAX_LINES);
  return (
    <div className={styles.leftOutLines}>
      {list(lines.slice(0, MAX_LINES))}
      {more.length ? (
        <details>
          <summary>Show {more.length} more</summary>
          {list(more)}
        </details>
      ) : null}
    </div>
  );
}
