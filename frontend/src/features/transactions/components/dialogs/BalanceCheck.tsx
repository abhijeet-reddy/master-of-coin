/** The rows against the totals the statement prints, on top of the review (#444). */
import { Check, TriangleAlert } from 'lucide-react';
import type { ParsedTransaction, Statement } from '@/api/types';
import { usePreferences } from '@/lib/preferences';
import { checkBalance, isAccount } from '../../lib/statement';
import dialogs from './Dialogs.module.css';
import styles from './StatementFile.module.css';

export function BalanceCheck({
  rows,
  statement,
}: {
  rows: readonly ParsedTransaction[];
  statement: Statement;
}) {
  const { fmt } = usePreferences();
  const check = checkBalance(rows, statement);
  if (!check)
    return (
      <p className={dialogs.hint}>
        This statement has no totals MOC can read, so check the rows against your PDF.
      </p>
    );
  // As printed, never converted: these figures are there to be compared with the PDF.
  const money = (amount: number) => fmt.money(amount, statement.currency);
  if (check.addsUp)
    return (
      <p className={styles.addsUp} role="status">
        <Check aria-hidden />
        <span>
          {isAccount(statement.bank)
            ? 'Every row matches the balance printed after it, up to the closing balance, '
            : 'The rows add up to the statement’s closing balance, '}
          {money(check.closing)}.
        </span>
      </p>
    );
  const [first, ...more] = check.rowsOff;
  return (
    <section className={styles.balance} aria-label="Balance check">
      <p role="status">
        <TriangleAlert aria-hidden />
        <span>
          <b>
            {check.by
              ? `The rows are ${money(Math.abs(check.by))} off the statement’s closing balance.`
              : 'The rows reach the closing balance, but other figures differ from the statement.'}
          </b>{' '}
          {first === undefined ? null : (
            <>
              Row {first + 1}, {rows[first].title}: the balance printed after it doesn’t follow from
              the one before.{' '}
              {more.length
                ? `The same goes for ${more.length} more ${more.length === 1 ? 'row' : 'rows'}. `
                : null}
            </>
          )}
          A row may be missing or misread, so compare them with your PDF. You can still import.
        </span>
      </p>
      <table>
        <thead>
          <tr>
            <th scope="col">
              <span className="sr-only">Total</span>
            </th>
            <th scope="col">Statement</th>
            <th scope="col">Rows</th>
          </tr>
        </thead>
        <tbody>
          {check.lines.map((l) => (
            <tr key={l.label} data-off={l.off || undefined}>
              <th scope="row">{l.label}</th>
              <td>{money(l.printed)}</td>
              <td>
                {money(l.rows)}
                {l.off ? (
                  <small>
                    {money(Math.abs(l.printed - l.rows))}{' '}
                    {l.rows < l.printed ? 'missing' : 'too much'}
                  </small>
                ) : null}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </section>
  );
}
