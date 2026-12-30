import { Link } from 'react-router-dom';
import type { BankImportItem, BankImportReport, BankImportStatus } from '@/api/types/bankProvider';
import { usePreferences } from '@/lib/preferences';
import { useAccountCurrencies } from '@/lib/useAccountCurrencies';
import { AccountMoney, Badge, Panel, Stat, StatGroup, Tone } from '@/ui';
import styles from './Jobs.module.css';

const STATUS: Record<BankImportStatus, { label: string; tone: Tone }> = {
  failed: { label: 'Failed', tone: Tone.Crit },
  created: { label: 'Imported', tone: Tone.Pos },
  linked: { label: 'Linked', tone: Tone.Accent },
  skipped: { label: 'Skipped', tone: Tone.Neutral },
};
const ORDER = Object.keys(STATUS) as BankImportStatus[];

/** Bank import result: counts, then every row with its outcome, the failed ones first. */
export function BankImportPanel({
  report,
  accountId,
}: {
  report: BankImportReport;
  accountId: string;
}) {
  const s = report.summary;
  const items = [...report.items].sort((a, b) => ORDER.indexOf(a.status) - ORDER.indexOf(b.status));
  return (
    <Panel title="Import result" flush>
      <StatGroup label="Import summary" fit>
        <Stat label="Rows" value={s.total} foot="Sent from the review" />
        <Stat
          label="Imported"
          value={s.created}
          foot={
            s.transfers
              ? `${s.transfers} as ${s.transfers === 1 ? 'a transfer' : 'transfers'}`
              : 'New transactions'
          }
        />
        <Stat label="Linked" value={s.linked} foot="To existing ones" />
        <Stat label="Skipped" value={s.skipped} foot="Already imported" />
        <Stat label="Failed" value={s.failed} foot="Nothing saved" />
      </StatGroup>
      {items.length === 0 ? (
        <p className={styles.empty}>No row was handled before the import stopped.</p>
      ) : (
        <ul className={`${styles.items} moc-stagger`} aria-label="Imported rows">
          {items.map((item, i) => (
            <Row key={`${item.external_transaction_id}-${i}`} item={item} accountId={accountId} />
          ))}
        </ul>
      )}
    </Panel>
  );
}

function Row({ item, accountId }: { item: BankImportItem; accountId: string }) {
  const { fmt } = usePreferences();
  const currencies = useAccountCurrencies();
  const title = item.title ?? 'Bank transaction';
  const status = STATUS[item.status];
  return (
    <li className={styles.item}>
      <div className={styles.main}>
        <p className={styles.itemTitle}>
          {item.transaction_id ? (
            <Link to={`/transactions/${item.transaction_id}`}>{title}</Link>
          ) : (
            title
          )}
        </p>
        <span className={styles.meta}>
          {item.date ? <span>{fmt.date(item.date)}</span> : null}
          {item.status === 'skipped' ? <span>Already imported</span> : null}
          {item.error ? <span className={styles.summaryErr}>{item.error}</span> : null}
          {item.sync_error ? (
            <span className={styles.summaryErr}>Its split was not sent. {item.sync_error}</span>
          ) : null}
        </span>
      </div>
      <span className={styles.itemEnd}>
        {item.amount ? (
          <AccountMoney amount={item.amount} accountId={accountId} currencies={currencies} />
        ) : null}
        <Badge tone={status.tone}>{status.label}</Badge>
      </span>
    </li>
  );
}
