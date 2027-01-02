/** For a CSV that never says which rows are money in: say so, and let the user pick them (#445). */
import { useId } from 'react';
import { toApiError } from '@/api/client';
import { Direction } from '@/api/types';
import { DateStyle } from '@/lib/format';
import { usePreferences } from '@/lib/preferences';
import { Checkbox, Money, SignDisplay } from '@/ui';
import type { ImportApi } from '../../hooks/useImport';
import type { CsvReading } from '../../lib/csvColumns';
import { readsLikeMoneyIn } from '../../lib/csvValues';
import { AlertKind } from '../alertKind';
import { FormAlert } from '../FormAlert';
import dialogs from './Dialogs.module.css';
import styles from './NoDirection.module.css';

const SAYS_NOTHING =
  'This file doesn’t say which rows are money in: no amount has a minus, Dr or Cr.';
const WAY = { [Direction.Out]: 'money out', [Direction.In]: 'money in' };

/** In the step that matches the columns. The rows themselves are picked in the review. */
export function NoDirection({ reading: { oneWay, rows } }: { reading: CsvReading }) {
  if (!oneWay) return null;
  const n = oneWay === Direction.Out ? rows.filter((r) => readsLikeMoneyIn(r.title)).length : 0;
  return (
    <FormAlert kind={AlertKind.Warn}>
      {SAYS_NOTHING} They all count as {WAY[oneWay]}.
      {n
        ? ` ${n} ${n === 1 ? 'row reads' : 'rows read'} like money in. You pick in the review.`
        : ''}
    </FormAlert>
  );
}

/** Above the review, with the rows that read like money in. None is changed without a tick. */
export function WhichWay({ imp }: { imp: ImportApi }) {
  const { fmt } = usePreferences();
  const note = useId();
  const { oneWay, rows: original } = imp.state;
  if (!oneWay) return null;
  const { plain, currency } = oneWay;
  const isIn = ({ amount }: { amount: string }) => Number(amount) > 0;
  // By the title in the file, so that editing one doesn't take the row away from here.
  const ask =
    plain === Direction.Out ? imp.rows.filter((_, i) => readsLikeMoneyIn(original[i].title)) : [];
  const count = ask.filter(isIn).length;
  const set = (rows: typeof ask, on: boolean) => {
    const ids = rows.filter((r) => isIn(r) !== on).map((r) => r.temp_id);
    if (!imp.direction.isPending && ids.length)
      imp.direction.mutate({ ids, to: on ? Direction.In : Direction.Out });
  };
  return (
    <section aria-label="Money in or out" className={dialogs.form}>
      <FormAlert kind={AlertKind.Warn}>
        {SAYS_NOTHING} They all start as {WAY[plain]}.
      </FormAlert>
      {ask.length ? (
        <fieldset className={styles.ask} aria-describedby={note}>
          <legend>
            {ask.length === 1 ? '1 row reads' : `${ask.length} rows read`} like money in
          </legend>
          <p id={note} className={dialogs.hint}>
            Tick {ask.length === 1 ? 'it if it is' : 'those that are'}. Untick to undo.
          </p>
          {ask.length > 1 ? (
            <Checkbox
              label="All of them"
              checked={count === ask.length ? true : count ? 'indeterminate' : false}
              onCheckedChange={(on) => set(ask, on)}
            />
          ) : null}
          <ul>
            {ask.map((r) => (
              <li key={r.temp_id}>
                <Checkbox
                  checked={isIn(r)}
                  onCheckedChange={(on) => set([r], on)}
                  label={
                    <span className={styles.row}>
                      <span>{r.title}</span>
                      <span>{fmt.date(r.date, DateStyle.Medium)}</span>
                      {/* A new key brings the changed amount in with its own fade. */}
                      <span key={r.amount} className={styles.amount}>
                        <Money amount={r.amount} currency={currency} sign={SignDisplay.Always} />
                      </span>
                    </span>
                  }
                />
              </li>
            ))}
          </ul>
        </fieldset>
      ) : null}
      <p className={dialogs.hint}>
        To change {ask.length ? 'any other row' : 'a row'},{' '}
        {plain === Direction.Out ? 'remove the minus from' : 'put a minus before'} its amount in the
        table below.
      </p>
      {imp.direction.isError ? (
        <FormAlert>{toApiError(imp.direction.error).message}</FormAlert>
      ) : null}
    </section>
  );
}
