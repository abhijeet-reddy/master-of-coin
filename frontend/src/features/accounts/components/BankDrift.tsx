import { Link } from 'react-router-dom';
import type { BankBalanceResponse, PendingPayment } from '@/api/types/bankProvider';
import { DateStyle, SignDisplay, toNumber } from '@/lib/format';
import { usePreferences } from '@/lib/preferences';
import { Badge, cx, Money, Stat, Tone, TotalFigure } from '@/ui';
import { bankDrift, bankVerdict, paymentCount, PENDING_MISSING } from '../lib/accountsModel';
import { DriftFigures } from './DriftFigures';
import { Notice } from './Notice';
import { NoticeKind } from './noticeKind';
import styles from './Accounts.module.css';

/** The ledger against the bank's balance, with the payments the bank has not settled apart (#368). */
export function BankDrift({ bank, currency }: { bank: BankBalanceResponse; currency: string }) {
  const { fmt } = usePreferences();
  const { pending, comparison } = bank;
  const verdict = bankVerdict(bank);
  const missing = PENDING_MISSING[pending.status];
  return (
    <div className={cx(styles.stack, styles.bankDrift)}>
      <DriftFigures drift={bankDrift(bank)} currency={currency} externalLabel="Bank says">
        {pending.count ? (
          <Stat
            label="Pending"
            value={
              pending.total === null ? (
                pending.count
              ) : (
                <TotalFigure
                  amount={toNumber(pending.total)}
                  currency={currency}
                  sign={SignDisplay.Always}
                />
              )
            }
            foot={pending.total === null ? undefined : paymentCount(pending.count)}
          />
        ) : null}
      </DriftFigures>
      {comparison.status === 'IN_SYNC' ? (
        <Badge tone={Tone.Pos} className={styles.verdict}>
          {verdict}
        </Badge>
      ) : (
        <Notice kind={comparison.status === 'DIFFERENT' ? NoticeKind.Warn : NoticeKind.Info}>
          {verdict}
        </Notice>
      )}
      {pending.payments?.length ? <PendingList payments={pending.payments} /> : null}
      {missing ? <p className={styles.hint}>{missing}</p> : null}
      <p className={styles.bankTime}>
        Bank data from{' '}
        <time dateTime={bank.updated_at}>{fmt.date(bank.updated_at, DateStyle.DateTime)}</time>
      </p>
    </div>
  );
}

function PendingList({ payments }: { payments: PendingPayment[] }) {
  const { fmt } = usePreferences();
  return (
    <ul className={styles.pending} aria-label="Pending payments">
      {payments.map((p, i) => (
        <li key={i}>
          <div className={styles.pendingMain}>
            <p>{p.title}</p>
            <span className={styles.pendingMeta}>
              <span>{fmt.date(p.date, DateStyle.Medium)}</span>
              {p.ledger_transaction ? (
                <span>
                  In your ledger as{' '}
                  <Link to={`/transactions/${p.ledger_transaction.id}`}>
                    {p.ledger_transaction.title}
                  </Link>
                </span>
              ) : null}
            </span>
          </div>
          <span className={styles.pendingEnd}>
            <Money amount={p.amount} currency={p.currency} />
            <Badge tone={Tone.Warn}>Pending</Badge>
          </span>
        </li>
      ))}
    </ul>
  );
}
