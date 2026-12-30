import { ExternalLink, RotateCw } from 'lucide-react';
import { useState } from 'react';
import { Link } from 'react-router-dom';
import type { BalanceCheck, BalanceReason, CurrencyBalanceCheck, Person } from '@/api/types';
import { usePreferences } from '@/lib/preferences';
import {
  Badge,
  Button,
  ControlSize,
  cx,
  GridCell,
  Money,
  Panel,
  PanelState,
  SignDisplay,
  Skeleton,
  Stat,
  StatGroup,
  Tone,
} from '@/ui';
import { useBalanceCheck, useSplitConfig } from '../hooks/usePeopleQueries';
import {
  groupReasons,
  isZero,
  linkedTransaction,
  owedText,
  reasonLabel,
  reasonNote,
} from '../lib/balanceCheck';
import { providerLabel } from '../lib/splitLink';
import styles from './BalanceCheck.module.css';

/** Rows shown before "Show all". */
const FIRST = 6;

/** The balance here next to the one on the split provider. Nothing for someone not linked. */
export function BalanceCheckPanel({ person }: { person: Person }) {
  const config = useSplitConfig(person.id);
  const check = useBalanceCheck(person.id, !!config.data);
  if (!config.data) return null;
  return (
    <GridCell span={12}>
      <Panel
        title="Balance check"
        flush
        actions={
          <>
            <span aria-live="polite">{check.data ? <Verdict check={check.data} /> : null}</span>
            <Button
              size={ControlSize.Sm}
              icon={<RotateCw aria-hidden />}
              loading={check.isFetching}
              onClick={() => void check.refetch()}
            >
              Check again
            </Button>
          </>
        }
      >
        <PanelState
          query={check}
          skeleton={
            <div className={styles.pad}>
              <Skeleton height={64} />
            </div>
          }
        >
          {(c) => <CheckBody check={c} />}
        </PanelState>
      </Panel>
    </GridCell>
  );
}

function Verdict({ check }: { check: BalanceCheck }) {
  if (check.matches === null) return <Badge>Not available</Badge>;
  return check.matches ? (
    <Badge tone={Tone.Pos}>Balances match</Badge>
  ) : (
    <Badge tone={Tone.Warn}>Balances differ</Badge>
  );
}

function CheckBody({ check }: { check: BalanceCheck }) {
  const provider = providerLabel(check.provider_type);
  return (
    <div className={styles.body}>
      {check.unavailable ? (
        <p className={styles.warn} role="status">
          {check.unavailable}
        </p>
      ) : null}
      {check.currencies.map((c) => (
        <CurrencyBlock key={c.currency} currency={c} provider={provider} />
      ))}
      {check.currencies.length === 0 && check.matches ? (
        <p className={styles.note}>Settled here and on {provider}.</p>
      ) : null}
      {check.reasons_unavailable && !check.matches ? (
        <p className={styles.warn} role="status">
          Could not work out what differs. {check.reasons_unavailable}
        </p>
      ) : null}
    </div>
  );
}

function CurrencyBlock({
  currency: c,
  provider,
}: {
  currency: CurrencyBalanceCheck;
  provider: string;
}) {
  const reasons = c.reasons ?? [];
  const { toCheck, skipped } = groupReasons(reasons);
  const figure = (amount: string | null) =>
    amount === null ? (
      <span className={styles.none}>Not available</span>
    ) : (
      <Money amount={amount} currency={c.currency} sign={SignDisplay.Always} converted={null} />
    );
  const agrees = isZero(c.difference);
  return (
    <section className={styles.currency} aria-label={`${c.currency} balance`}>
      <StatGroup label={`${c.currency} balance`} fit>
        <Stat label={`${c.currency} here`} value={figure(c.balance)} foot={owedText(c.balance)} />
        <Stat
          label={`${c.currency} on ${provider}`}
          value={figure(c.provider_balance)}
          foot={c.provider_balance === null ? undefined : owedText(c.provider_balance)}
        />
        <Stat
          label="Difference"
          value={
            <span className={cx(c.difference !== null && !agrees && styles.differs)}>
              {figure(c.difference)}
            </span>
          }
          foot={c.difference === null || agrees ? undefined : `here minus ${provider}`}
        />
      </StatGroup>
      {agrees && reasons.length ? (
        <p className={styles.note}>
          The balances match. The entries below are not the same on both sides, but cancel out.
        </p>
      ) : null}
      <ReasonList
        title="What differs"
        reasons={toCheck}
        currency={c.currency}
        provider={provider}
      />
      <ReasonList
        title="Not synced on purpose"
        reasons={skipped}
        currency={c.currency}
        provider={provider}
      />
      {c.unexplained && !isZero(c.unexplained) ? (
        <p className={styles.note}>
          <Money
            amount={c.unexplained}
            currency={c.currency}
            sign={SignDisplay.Always}
            converted={null}
          />{' '}
          of the difference has no single expense behind it. {provider} can move a debt from one
          person to another, for example when a group simplifies its debts.
        </p>
      ) : null}
    </section>
  );
}

function ReasonList({
  title,
  reasons,
  currency,
  provider,
}: {
  title: string;
  reasons: BalanceReason[];
  currency: string;
  provider: string;
}) {
  const [all, setAll] = useState(false);
  if (!reasons.length) return null;
  const shown = all ? reasons : reasons.slice(0, FIRST);
  return (
    <div className={styles.group}>
      <h3 className={styles.kicker}>
        {title} <span>{reasons.length}</span>
      </h3>
      <ul className={cx(styles.list, 'moc-stagger')} aria-label={`${title} in ${currency}`}>
        {shown.map((r) => (
          <ReasonRow
            key={r.transaction_id ?? r.external_expense_id}
            reason={r}
            currency={currency}
            provider={provider}
          />
        ))}
      </ul>
      {reasons.length > FIRST ? (
        <div className={styles.more}>
          <Button size={ControlSize.Sm} aria-expanded={all} onClick={() => setAll(!all)}>
            {all ? 'Show fewer' : `Show all ${reasons.length}`}
          </Button>
        </div>
      ) : null}
    </div>
  );
}

function ReasonRow({
  reason: r,
  currency,
  provider,
}: {
  reason: BalanceReason;
  currency: string;
  provider: string;
}) {
  const { fmt } = usePreferences();
  const { label, tone } = reasonLabel(r);
  const note = reasonNote(r, provider);
  const transaction = linkedTransaction(r);
  const side = (amount: string | null) =>
    amount === null ? 'none' : fmt.money(amount, currency, { sign: SignDisplay.Always });
  return (
    <li className={styles.row}>
      <div className={styles.what}>
        <span className={styles.title}>
          {transaction ? <Link to={`/transactions/${transaction}`}>{r.title}</Link> : r.title}
        </span>
        <span className={styles.meta}>
          <Badge tone={tone}>{label}</Badge>
          <span>{fmt.date(r.date)}</span>
          {r.expense_url ? (
            <a
              href={r.expense_url}
              target="_blank"
              rel="noreferrer"
              aria-label={`${r.title} on ${provider}`}
            >
              {provider}
              <ExternalLink aria-hidden />
            </a>
          ) : null}
        </span>
        {note ? <span className={styles.reasonNote}>{note}</span> : null}
      </div>
      <span className={styles.sides}>
        <span>
          Here <b>{side(r.amount)}</b>
        </span>
        <span>
          {provider} <b>{side(r.provider_amount)}</b>
        </span>
      </span>
    </li>
  );
}
