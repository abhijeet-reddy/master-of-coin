import { ArrowDownLeft, ArrowUpRight, RotateCcw } from 'lucide-react';
import type { CSSProperties, ReactNode } from 'react';
import { Link } from 'react-router-dom';
import type { Transaction, TransferInfo } from '@/api/types';
import { DateStyle } from '@/lib/format';
import { figurePair } from '@/lib/figurePair';
import { rateBetween } from '@/lib/fx';
import { usePreferences } from '@/lib/preferences';
import { useAccountCurrencies } from '@/lib/useAccountCurrencies';
import {
  AccountMoney,
  Badge,
  Button,
  ControlSize,
  cx,
  Money,
  MoneySize,
  SignDisplay,
  Tone,
} from '@/ui';
import { useRestore } from '../hooks/useTxMutations';
import { ledgerRow, otherLeg, splitLines, type LedgerContext, type LedgerRow } from '../lib/ledger';
import { partViews, UNCATEGORISED_NAME, type PartView } from '../lib/parts';
import { SplitSyncBadge } from './SplitSyncBadge';
import { TxBadges } from './TxBadges';
import { TxTile } from './TxTile';
import { Uncategorised } from './Uncategorised';
import styles from './Transactions.module.css';

const TAPE = [
  'var(--viz-cat-2)',
  'var(--viz-cat-3)',
  'var(--viz-cat-4)',
  'var(--viz-cat-5)',
  'var(--viz-cat-6)',
  'var(--viz-cat-7)',
];

function moneyWord({ amount, payment, transfer }: LedgerRow): string {
  const out = amount < 0;
  if (payment) return out ? 'Payment sent' : 'Payment received';
  if (transfer) return out ? 'Transfer out' : 'Transfer in';
  return out ? 'Money out' : 'Money in';
}
const sw = (c: string) => ({ '--c': c }) as CSSProperties;

/** The transaction's full picture; shared by the drawer and `/transactions/:id`. */
export function TxDetail({ tx, ctx }: { tx: Transaction; ctx: LedgerContext }) {
  const { fmt, display } = usePreferences();
  const restore = useRestore();
  const row = ledgerRow(tx, ctx);
  const account = ctx.accounts.get(tx.account_id);
  const out = row.amount < 0;
  const rate = row.currency !== ctx.base ? rateBetween(row.currency, ctx.base, ctx.rates) : null;
  const { lead, second, word } = figurePair(
    { amount: row.amount, currency: row.currency },
    row.converted === null ? null : { amount: row.converted, currency: ctx.base },
    display
  );
  const split = splitLines(tx, ctx.people);
  const participants = tx.debt_metadata?.expense_participants ?? [];
  const parts = partViews(tx, ctx.categories);
  const partColor = (p: PartView, i: number) => p.color ?? TAPE[i % TAPE.length];

  return (
    <article className={`${styles.dd} moc-stagger`} aria-label={tx.title}>
      {tx.deleted_at ? (
        <div className={styles.banner} role="status">
          <span>
            In Trash since {fmt.date(tx.deleted_at, DateStyle.Medium)}
            {tx.permanent_delete_at
              ? `. Deleted for good on ${fmt.date(tx.permanent_delete_at, DateStyle.Medium)}.`
              : '.'}
          </span>
          <Button
            size={ControlSize.Sm}
            icon={<RotateCcw aria-hidden />}
            onClick={() => void restore([tx.id])}
          >
            Restore
          </Button>
        </div>
      ) : null}

      <header className={styles.ddHead}>
        <TxTile row={row} large />
        <div>
          <h3>{tx.title || 'Untitled'}</h3>
          <span className={styles.eq}>
            <time dateTime={tx.date}>
              {fmt.date(tx.date, DateStyle.Medium)}, {fmt.date(tx.date, DateStyle.Time)}
            </time>
          </span>
        </div>
      </header>

      <div className={styles.ddAmt}>
        <p className={styles.kicker}>
          {out ? <ArrowUpRight aria-hidden /> : <ArrowDownLeft aria-hidden />}
          {moneyWord(row)}
        </p>
        <div className={styles.ddFig}>
          <Money {...lead} sign={SignDisplay.Always} size={MoneySize.Large} converted={null} />
        </div>
        {second ? (
          <span className={styles.eq}>
            {word} {fmt.money(second.amount, second.currency, { sign: SignDisplay.Always })}
            {rate ? ` at ${rate.toFixed(4)}` : ''}
          </span>
        ) : row.currency !== ctx.base ? (
          <span className={styles.eq}>
            No {row.currency} to {ctx.base} rate available
          </span>
        ) : null}
      </div>

      <div className={styles.ddBadges}>
        <TxBadges row={row} base={ctx.base} />
      </div>

      <dl className={styles.kv}>
        {row.payment ? (
          <>
            <dt>{row.payment.into ? 'From' : 'To'}</dt>
            <dd>{row.payment.person ?? 'Not recorded'}</dd>
            <dt>In reports</dt>
            <dd>Not income or spending</dd>
          </>
        ) : (
          <>
            <dt>Category</dt>
            <dd>
              {row.uncategorised ? (
                <Uncategorised text={row.categoryText} />
              ) : row.transfer ? (
                'Transfer'
              ) : (
                (row.categoryText ?? UNCATEGORISED_NAME)
              )}
            </dd>
          </>
        )}
        <dt>Account</dt>
        <dd>
          {tx.debt_metadata ? (
            'None, paid by someone else'
          ) : account ? (
            <Link to={`/accounts/${account.id}`}>{account.name}</Link>
          ) : (
            'Unknown account'
          )}
          <Badge>{row.currency}</Badge>
        </dd>
        {tx.transfer_info ? (
          <>
            <dt>{out ? 'Sent to' : 'Received from'}</dt>
            <dd>
              <Link to={`/accounts/${tx.transfer_info.linked_account_id}`}>
                {tx.transfer_info.linked_account_name}
              </Link>
            </dd>
            <OtherLeg tx={tx} info={tx.transfer_info} />
          </>
        ) : null}
        {tx.debt_metadata ? (
          <>
            <dt>Paid by</dt>
            <dd>{tx.debt_metadata.payer_person_name}</dd>
            <dt>Total cost</dt>
            <dd>
              <Money
                amount={tx.debt_metadata.total_cost}
                currency={row.currency}
                sign={SignDisplay.Never}
              />
            </dd>
          </>
        ) : null}
      </dl>

      {parts.length ? (
        <section className={styles.sec} aria-labelledby={`parts-${tx.id}`}>
          <div className={styles.secHead}>
            <h4 id={`parts-${tx.id}`} className={styles.phTitle}>
              Categories
            </h4>
            <span className={styles.micro}>{parts.length} parts</span>
          </div>
          <div className={styles.tape} aria-hidden>
            {parts.map((p, i) => (
              <span key={p.id} style={{ ...sw(partColor(p, i)), flex: p.amount }} />
            ))}
          </div>
          <dl className={styles.kv}>
            {parts.map((p, i) => (
              <SplitLine
                key={p.id}
                label={
                  <span>
                    {p.uncategorised ? <Uncategorised /> : p.name}
                    {p.note ? <small className={styles.partNote}>{p.note}</small> : null}
                  </span>
                }
                color={partColor(p, i)}
              >
                <Money amount={p.amount} currency={row.currency} sign={SignDisplay.Never} />
              </SplitLine>
            ))}
          </dl>
        </section>
      ) : null}

      {split ? (
        <section className={styles.sec} aria-labelledby={`split-${tx.id}`}>
          <div className={styles.secHead}>
            <h4 id={`split-${tx.id}`} className={styles.phTitle}>
              {row.payment ? 'Settles' : 'Split'}
            </h4>
            {split.total !== null ? (
              <span className={styles.micro}>
                {split.people} {split.people === 1 ? 'person' : 'people'}
              </span>
            ) : null}
          </div>
          {split.total !== null ? (
            <div className={styles.tape} aria-hidden>
              {split.own ? (
                <span style={{ ...sw('var(--accent)'), flex: split.own.amount }} />
              ) : null}
              {split.others.map((o, i) => (
                <span key={o.id} style={{ ...sw(TAPE[i % TAPE.length]), flex: o.amount }} />
              ))}
            </div>
          ) : null}
          <dl className={styles.kv}>
            {split.own ? (
              <SplitLine
                label={split.own.label}
                color={split.total !== null ? 'var(--accent)' : undefined}
              >
                <Money amount={split.own.amount} currency={row.currency} sign={SignDisplay.Never} />
              </SplitLine>
            ) : null}
            {split.others.map((o, i) => (
              <SplitLine
                key={o.id}
                label={o.label}
                color={split.total !== null ? TAPE[i % TAPE.length] : undefined}
              >
                <Money amount={o.amount} currency={row.currency} sign={SignDisplay.Never} />
                <SplitSyncBadge splitId={o.id} />
              </SplitLine>
            ))}
            {split.total !== null ? (
              <>
                <dt className={styles.tot}>Total</dt>
                <dd className={styles.tot}>
                  <Money amount={split.total} currency={row.currency} sign={SignDisplay.Never} />
                </dd>
              </>
            ) : null}
          </dl>
        </section>
      ) : null}

      {participants.length ? (
        <section className={styles.sec} aria-labelledby={`part-${tx.id}`}>
          <div className={styles.secHead}>
            <h4 id={`part-${tx.id}`} className={styles.phTitle}>
              Expense breakdown
            </h4>
          </div>
          <dl className={styles.kv}>
            {participants.map((p, i) => (
              <SplitLine
                key={`${p.name}-${i}`}
                label={`${p.name} share`}
                color={TAPE[i % TAPE.length]}
              >
                {Number(p.paid_share) > 0 ? <Badge tone={Tone.Pos}>Paid</Badge> : null}
                <Money amount={p.owed_share} currency={row.currency} sign={SignDisplay.Never} />
              </SplitLine>
            ))}
          </dl>
        </section>
      ) : null}

      <section className={styles.sec} aria-labelledby={`notes-${tx.id}`}>
        <h4 id={`notes-${tx.id}`} className={styles.phTitle}>
          Notes
        </h4>
        <p className={cx(styles.note, !tx.notes?.trim() && styles.noteDim)}>
          {tx.notes?.trim() || 'No notes'}
        </p>
      </section>
    </article>
  );
}

/** The amount on the transfer's other side, in that account's currency. */
function OtherLeg({ tx, info }: { tx: Transaction; info: TransferInfo }) {
  const currencies = useAccountCurrencies();
  const own = currencies.currencyOf(tx.account_id);
  const linked = currencies.currencyOf(info.linked_account_id);
  // Which row to show depends on both currencies, so wait rather than show one and take it back.
  if (currencies.pending && !(own && linked)) return null;
  const leg = otherLeg(
    { amount: tx.amount, currency: own },
    { amount: info.linked_amount, currency: linked }
  );
  if (!leg) return null;
  return (
    <>
      <dt>Other leg</dt>
      <dd>
        <AccountMoney
          amount={info.linked_amount}
          accountId={info.linked_account_id}
          currencies={currencies}
          sign={SignDisplay.Always}
        />
        {leg.delta !== null ? (
          <Badge tone={Tone.Warn}>{leg.delta > 0 ? 'Less arrived' : 'More arrived'}</Badge>
        ) : null}
      </dd>
    </>
  );
}

function SplitLine({
  label,
  color,
  children,
}: {
  label: ReactNode;
  /** Its colour in the bar above, when there is one. */
  color?: string;
  children: ReactNode;
}) {
  return (
    <>
      <dt>
        {color ? <span className={styles.sw} style={sw(color)} aria-hidden /> : null}
        {label}
      </dt>
      <dd>{children}</dd>
    </>
  );
}
