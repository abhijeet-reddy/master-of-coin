import { ArrowLeftRight, NotebookText, Split } from 'lucide-react';
import { Link } from 'react-router-dom';
import { DateStyle, SignDisplay } from '@/lib/format';
import { convert, type RateTable } from '@/lib/fx';
import { usePreferences } from '@/lib/preferences';
import {
  Badge,
  ButtonVariant,
  CellAlign,
  ControlSize,
  EmptyState,
  Money,
  Panel,
  Skeleton,
  Table,
  Td,
  Th,
  Tr,
  buttonClass,
} from '@/ui';
import {
  useAccountsWithArchived,
  useCategoryList,
  useRecentTransactions,
} from '../hooks/useDashboardQueries';
import { combineQueries } from '@/lib/panelQuery';
import { activityRows, UNCATEGORISED, type ActivityRow } from '../lib/dashboardModel';
import { PaymentBadges } from '@/features/transactions/components/TxBadges';
import { Uncategorised } from '@/features/transactions/components/Uncategorised';
import { usePeople } from '@/features/transactions/hooks/useTxQueries';
import { byId } from '@/features/transactions/lib/ledger';
import { hasForeignDebt } from '@/lib/txCurrency';
import { useRates } from '@/lib/useRates';
import { PanelState } from '@/ui/PanelState';
import styles from './Dashboard.module.css';

/** The latest transactions; each title opens the transaction. */
export function RecentActivityPanel() {
  const query = combineQueries(
    useRecentTransactions(),
    useAccountsWithArchived(),
    useCategoryList()
  );
  const people = usePeople();
  const { prefs } = usePreferences();
  const base = prefs.default_currency;
  const foreign =
    (query.data?.[1] ?? []).some((a) => String(a.currency) !== base) ||
    hasForeignDebt(query.data?.[0], base);
  const rates = useRates(base, foreign);
  return (
    <Panel
      title="Recent activity"
      actions={
        <Link to="/transactions" className={buttonClass(ButtonVariant.Ghost, ControlSize.Sm)}>
          View all
        </Link>
      }
      flush
    >
      <PanelState
        query={query}
        skeleton={
          <div className={styles.pad}>
            <Skeleton lines={8} height={14} />
          </div>
        }
        empty={([recent]) =>
          recent.length === 0 ? (
            <EmptyState
              compact
              title="No transactions yet"
              action={
                <Link
                  to="/transactions"
                  className={buttonClass(ButtonVariant.Primary, ControlSize.Sm)}
                >
                  Go to transactions
                </Link>
              }
            />
          ) : null
        }
      >
        {([recent, accounts, categories]) => (
          <div className={styles.activity}>
            <ActivityTable
              rows={activityRows(recent, accounts, categories, byId(people.data))}
              rates={rates.data ?? null}
            />
          </div>
        )}
      </PanelState>
    </Panel>
  );
}

function ActivityTable({ rows, rates }: { rows: ActivityRow[]; rates: RateTable | null }) {
  const { fmt, prefs, savedCurrency } = usePreferences();
  const base = prefs.default_currency;
  return (
    <Table caption="Recent transactions" hideCaption>
      <thead>
        <tr>
          <Th className={styles.wideOnly}>Date</Th>
          <Th>Title</Th>
          <Th className={styles.wideOnly}>Category</Th>
          <Th className={styles.wideOnly}>Account</Th>
          <Th align={CellAlign.End}>Amount</Th>
        </tr>
      </thead>
      <tbody>
        {rows.map((r) => {
          const eq =
            r.currency && r.currency !== base ? convert(r.amount, r.currency, base, rates) : null;
          return (
            <Tr key={r.id} clickable>
              <Td className={`${styles.nowrap} ${styles.wideOnly}`}>
                {fmt.date(r.date, DateStyle.DayMonth)}
              </Td>
              <Td>
                <Link to={`/transactions/${r.id}`} className={styles.txTitle}>
                  {r.title}
                </Link>
                <span className={styles.narrowOnly}>
                  {fmt.date(r.date, DateStyle.DayMonth)}, {r.accountName}
                  {r.uncategorised ? (
                    <span className={styles.needsCategory}>
                      <Uncategorised text={r.categoryName} />
                    </span>
                  ) : null}
                </span>
                <TxBadges row={r} />
              </Td>
              <Td className={styles.wideOnly}>
                {r.uncategorised ? (
                  <Uncategorised text={r.categoryName} />
                ) : r.categoryName ? (
                  <span className={styles.cat}>
                    <i
                      className={styles.swatch}
                      style={{ background: r.categoryColor ?? 'var(--viz-other)' }}
                      aria-hidden
                    />
                    {r.categoryName}
                  </span>
                ) : (
                  <span className={styles.dim}>{UNCATEGORISED}</span>
                )}
              </Td>
              <Td className={styles.wideOnly}>
                <span className={styles.account}>{r.accountName}</span>
              </Td>
              <Td align={CellAlign.End}>
                <Money
                  amount={r.amount}
                  currency={r.currency || savedCurrency}
                  sign={SignDisplay.Always}
                  converted={eq != null ? { amount: eq, currency: base } : null}
                />
              </Td>
            </Tr>
          );
        })}
      </tbody>
    </Table>
  );
}

function TxBadges({ row }: { row: ActivityRow }) {
  if (!row.split && !row.payment && !row.transferTo && !row.hasNote) return null;
  return (
    <span className={styles.badges}>
      {row.payment ? <PaymentBadges payment={row.payment} /> : null}
      {row.split ? (
        <Badge icon={<Split aria-hidden />}>
          Split {row.split.name}
          {row.split.count > 1 ? ` +${row.split.count - 1}` : ''}
        </Badge>
      ) : null}
      {row.transferTo ? (
        <Badge icon={<ArrowLeftRight aria-hidden />}>Transfer {row.transferTo}</Badge>
      ) : null}
      {row.hasNote ? <Badge icon={<NotebookText aria-hidden />}>Note</Badge> : null}
    </span>
  );
}
