import { useEffect, useRef, useSyncExternalStore } from 'react';
import { ArrowRight, CircleAlert, ExternalLink } from 'lucide-react';
import { answerConfirmation, confirmationStore } from '@/api/externalWrites';
import type {
  ExternalFieldChange,
  ExternalWrite,
  ExternalWriteAction,
  PersonEffect,
} from '@/api/types/externalWrites';
import { usePreferences } from '@/lib/preferences';
import { Button, ButtonVariant, Dialog, Money, SignDisplay } from '@/ui';
import styles from './ConfirmExternalWrites.module.css';

const CONFIRM_ONE: Record<ExternalWriteAction, string> = {
  create: 'Add expense',
  update: 'Update expense',
  delete: 'Delete expense',
  restore: 'Bring back expense',
  create_group: 'Create group',
  connect: 'Sign in',
  fetch: 'Fetch',
  unknown: 'Continue anyway',
};

const FIELD: Record<ExternalFieldChange['field'], string> = {
  title: 'Title',
  total: 'Total',
  date: 'Date',
  group: 'Group',
};

/**
 * The control that was last used outside this dialog. The button that sent the request is
 * disabled while it waits, which drops the focus before the dialog can remember it.
 */
function useReturnFocus(open: boolean) {
  const last = useRef<HTMLElement | null>(null);
  useEffect(() => {
    if (open) return;
    const remember = (e: FocusEvent) => {
      const el = e.target as HTMLElement;
      if (el.matches('button, a, input, select, textarea')) last.current = el;
    };
    document.addEventListener('focusin', remember);
    return () => document.removeEventListener('focusin', remember);
  }, [open]);
  return (event: Event) => {
    const el = last.current;
    if (!el?.isConnected || el.matches(':disabled')) return;
    event.preventDefault();
    el.focus();
  };
}

/**
 * Lists what the pending request writes outside Master of Coin and waits for a yes. Mounted
 * once: the HTTP client opens it whenever the server asks for a confirmation (#114).
 */
export function ConfirmExternalWrites() {
  const { open, writes } = useSyncExternalStore(
    confirmationStore.subscribe,
    confirmationStore.getSnapshot
  );
  const returnFocus = useReturnFocus(open);
  const deletes = writes.some((w) => w.action === 'delete');
  const label =
    writes.length === 1 ? CONFIRM_ONE[writes[0].action] : `Confirm ${writes.length} changes`;

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => !next && answerConfirmation(false)}
      title="Confirm outside changes"
      description="Nothing is saved until you confirm."
      hazard={deletes}
      onCloseAutoFocus={returnFocus}
      footer={
        <>
          <Button onClick={() => answerConfirmation(false)}>Cancel</Button>
          <Button
            variant={deletes ? ButtonVariant.Danger : ButtonVariant.Primary}
            onClick={() => answerConfirmation(true)}
          >
            {label}
          </Button>
        </>
      }
    >
      <ul className={styles.list}>
        {writes.map((write, i) => (
          <Write key={i} write={write} />
        ))}
      </ul>
    </Dialog>
  );
}

function Write({ write }: { write: ExternalWrite }) {
  const { summary, expense_url, changes, people, currency, note, action } = write;
  const currencyBefore = write.currency_before ?? currency;
  return (
    <li className={styles.write} data-action={action}>
      <h3 className={styles.summary}>{summary}</h3>
      {changes.length ? (
        <dl className={styles.changes}>
          {changes.map((c) => (
            <div key={c.field}>
              <dt>{FIELD[c.field]}</dt>
              <dd>
                <Change change={c} currency={currency} currencyBefore={currencyBefore} />
              </dd>
            </div>
          ))}
        </dl>
      ) : null}
      {people.length ? (
        <People
          people={people}
          currency={currency}
          currencyBefore={currencyBefore}
          action={action}
        />
      ) : null}
      {note ? (
        <p className={styles.note}>
          {action === 'unknown' ? <CircleAlert aria-hidden /> : null}
          <span>{note}</span>
        </p>
      ) : null}
      {expense_url ? (
        <a className={styles.link} href={expense_url} target="_blank" rel="noreferrer">
          View the expense as it is now
          <ExternalLink aria-hidden />
        </a>
      ) : null}
    </li>
  );
}

function Change({
  change,
  currency,
  currencyBefore,
}: {
  change: ExternalFieldChange;
  currency?: string;
  currencyBefore?: string;
}) {
  const { fmt } = usePreferences();
  const show = (value: string, inCurrency = currency) => {
    if (change.field === 'total') return <Figure amount={value} currency={inCurrency} />;
    if (change.field === 'date') return fmt.date(value);
    return value;
  };
  const { before, after } = change;
  if (before === null || after === null) {
    const only = after ?? before ?? '';
    if (change.field === 'group')
      return after === null ? <>Moves out of {only}</> : <>Moves into {only}</>;
    return <span>{show(only)}</span>;
  }
  return (
    <span className={styles.move}>
      <s>
        <span className="sr-only">from </span>
        {show(before, currencyBefore)}
      </s>
      <ArrowRight aria-hidden />
      <span>
        <span className="sr-only">to </span>
        {show(after)}
      </span>
    </span>
  );
}

/** One row per person: what they owe now, after, and the difference. */
function People({
  people,
  currency,
  currencyBefore,
  action,
}: {
  people: PersonEffect[];
  currency?: string;
  currencyBefore?: string;
  action: ExternalWriteAction;
}) {
  if (people.every((p) => p.change !== null && Number(p.change) === 0)) {
    return <p className={styles.note}>What people owe stays the same.</p>;
  }
  // A new expense has no "now", and one that could not be read has none to show.
  const compare = action !== 'create' && people.every((p) => p.owes_before !== null);
  // Amounts in two currencies have no difference to show.
  const showChange = compare && people.every((p) => p.change !== null);
  return (
    <table className={styles.people}>
      <thead>
        <tr>
          <th scope="col">Person</th>
          {compare ? <th scope="col">Owes now</th> : null}
          <th scope="col">{compare ? 'After' : 'Owes'}</th>
          {showChange ? <th scope="col">Change</th> : null}
        </tr>
      </thead>
      <tbody>
        {people.map((p, i) => (
          <tr key={i}>
            <th scope="row">{p.name}</th>
            {compare ? (
              <td>
                <Owes amount={p.owes_before} currency={currencyBefore} />
              </td>
            ) : null}
            <td>
              <Owes amount={p.owes_after} currency={currency} />
            </td>
            {showChange ? (
              <td>
                <Money
                  amount={p.change}
                  currency={currency}
                  sign={SignDisplay.Always}
                  converted={null}
                  className={styles.change}
                />
              </td>
            ) : null}
          </tr>
        ))}
      </tbody>
    </table>
  );
}

function Owes({ amount, currency }: { amount: string | null; currency?: string }) {
  return (
    <>
      {Number(amount) < 0 ? <span className={styles.owed}>is owed </span> : null}
      <Figure amount={amount} currency={currency} />
    </>
  );
}

function Figure({ amount, currency }: { amount: string | null; currency?: string }) {
  return <Money amount={amount} currency={currency} sign={SignDisplay.Never} converted={null} />;
}
