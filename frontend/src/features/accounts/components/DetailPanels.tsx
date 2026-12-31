import {
  Archive,
  ArchiveRestore,
  Layers,
  Link2,
  MoreHorizontal,
  Pencil,
  RefreshCw,
  Trash2,
  TriangleAlert,
  Unplug,
  Wallet,
} from 'lucide-react';
import { useState } from 'react';
import { Link, useNavigate } from 'react-router-dom';
import { AreaChart } from '@/charts';
import { PriceSourceType, type Account } from '@/api/types';
import { isInvestmentType, typeMeta } from '@/lib/accountTypes';
import { combineQueries } from '@/lib/panelQuery';
import { figurePair } from '@/lib/figurePair';
import { DateStyle, SignDisplay, toNumber } from '@/lib/format';
import { usePreferences } from '@/lib/preferences';
import { useShownCurrency } from '@/lib/useShownCurrency';
import {
  Badge,
  Button,
  ButtonVariant,
  ConfirmDialog,
  ControlSize,
  EmptyState,
  ErrorState,
  Field,
  IconButton,
  Menu,
  MenuItem,
  MenuSeparator,
  Money,
  MoneySize,
  Panel,
  PanelState,
  Select,
  Skeleton,
  Stat,
  StatGroup,
  Tone,
} from '@/ui';
import { useAccountDialogs } from '../hooks/accountDialogs';
import { useConnectBank, useDisconnect, useLinkBankAccount } from '../hooks/useAccountMutations';
import {
  historyStart,
  HISTORY_DAYS,
  useBankBalance,
  useExternalAccounts,
  useHistoryTransactions,
  useLatestPortfolioSync,
} from '../hooks/useAccountQueries';
import { useAccountSync } from '../hooks/useAccountSync';
import { useHoldings, useRefreshPrices, useValueHistory } from '../hooks/useHoldings';
import { isUnitAccount, pricesLine } from '../lib/unitsModel';
import { SyncRangeButton } from './SyncRangeButton';
import {
  balanceHistory,
  consentLapsed,
  isArchived,
  portfolioDrift,
  ProviderKind,
  RECONNECT_STATUS,
  ReconnectReason,
  type Converted,
  type ProviderState,
} from '../lib/accountsModel';
import { BankDrift } from './BankDrift';
import { DriftFigures } from './DriftFigures';
import { Notice } from './Notice';
import { NoticeKind } from './noticeKind';
import styles from './Accounts.module.css';

/** Balance, tags, notes and the account's own actions. */
export function SummaryPanel({
  account,
  converted,
  base,
}: {
  account: Account;
  converted: Converted;
  base: string;
}) {
  const { fmt, display } = usePreferences();
  const dialogs = useAccountDialogs();
  const meta = typeMeta(account.account_type);
  const archived = isArchived(account);
  const cur = String(account.currency);
  const { lead, second, word } = figurePair(
    { amount: account.balance, currency: cur },
    cur === base || converted.value === null ? null : { amount: converted.value, currency: base },
    display
  );
  return (
    <Panel title="Account" actions={<SummaryMenu account={account} />} flush>
      <div className={styles.pad}>
        <div className={styles.hero}>
          <div className={styles.tags}>
            <Badge>{meta.label}</Badge>
            <Badge>{cur}</Badge>
            {meta.liability ? (
              <Badge tone={Tone.Crit} icon={<TriangleAlert aria-hidden />}>
                Liability
              </Badge>
            ) : null}
            {archived ? <Badge tone={Tone.Warn}>Archived</Badge> : null}
            {account.price_old ? <Badge tone={Tone.Warn}>Old price</Badge> : null}
          </div>
          <span className={styles.kicker}>{meta.liability ? 'Owed' : 'Balance'}</span>
          <Money {...lead} size={MoneySize.Large} converted={second ? null : undefined} />
          {second ? (
            <span className={styles.eq}>
              {word} {fmt.money(second.amount, second.currency)} at{' '}
              {(converted.rate ?? 0).toFixed(4)}
            </span>
          ) : null}
          {isUnitAccount(account) ? (
            <span className={styles.eq}>{pricesLine(account, fmt, DateStyle.Medium)}</span>
          ) : null}
        </div>
      </div>
      {archived ? (
        <div className={styles.pad}>
          <Notice kind={NoticeKind.Warn}>
            Archived {account.archived_at ? fmt.date(account.archived_at, DateStyle.Medium) : ''}.
            It is hidden from pickers and cannot sync, but still counts toward net worth.
          </Notice>
          <div className={styles.actionsRow}>
            <Button
              icon={<ArchiveRestore aria-hidden />}
              onClick={() => dialogs.confirmArchive(account)}
            >
              Unarchive
            </Button>
          </div>
        </div>
      ) : isUnitAccount(account) ? (
        <UnitActions account={account} />
      ) : isInvestmentType(account.account_type) ? (
        <div className={styles.pad}>
          <Button icon={<Wallet aria-hidden />} onClick={() => dialogs.openBalance(account)}>
            Update value
          </Button>
        </div>
      ) : null}
      {account.notes ? (
        <div className={styles.notes}>
          <span className={styles.kicker}>Notes</span>
          <p>{account.notes}</p>
        </div>
      ) : null}
    </Panel>
  );
}

function SummaryMenu({ account }: { account: Account }) {
  const dialogs = useAccountDialogs();
  const navigate = useNavigate();
  const archived = isArchived(account);
  return (
    <Menu
      label={`Actions for ${account.name}`}
      trigger={
        <IconButton
          label={`Actions for ${account.name}`}
          icon={<MoreHorizontal />}
          size={ControlSize.Sm}
        />
      }
    >
      <MenuItem icon={<Pencil aria-hidden />} onSelect={() => dialogs.openEdit(account)}>
        Edit
      </MenuItem>
      <MenuItem
        icon={archived ? <ArchiveRestore aria-hidden /> : <Archive aria-hidden />}
        onSelect={() => dialogs.confirmArchive(account)}
      >
        {archived ? 'Unarchive' : 'Archive'}
      </MenuItem>
      <MenuSeparator />
      <MenuItem
        icon={<Trash2 aria-hidden />}
        danger
        onSelect={() =>
          dialogs.confirmDelete(account, () => void navigate('/accounts', { replace: true }))
        }
      >
        Delete
      </MenuItem>
    </Menu>
  );
}

interface ChartPoint {
  /** `YYYY-MM-DD` */
  day: string;
  value: number;
}

/** The change over the period in words, then the line. */
function HistoryChart({
  title,
  currency,
  points,
}: {
  title: string;
  currency: string;
  points: ChartPoint[];
}) {
  const { fmt } = usePreferences();
  const change = points.length > 1 ? points[points.length - 1].value - points[0].value : 0;
  return (
    <>
      <p className={change >= 0 ? styles.deltaUp : styles.deltaDown}>
        <span>{change >= 0 ? 'Up' : 'Down'}</span>
        <Money amount={Math.abs(change)} currency={currency} sign={SignDisplay.Never} />
        <span className={styles.since}>since {fmt.date(points[0]?.day, DateStyle.DayMonth)}</span>
      </p>
      <AreaChart
        title={title}
        height={220}
        includeZero={false}
        format={(n) => fmt.money(n, currency)}
        axisFormat={(n) => fmt.money(n, currency, { compact: true })}
        data={points.map((p) => ({
          label: fmt.date(p.day, DateStyle.DayMonth),
          value: p.value,
        }))}
      />
    </>
  );
}

/**
 * For an account that is, or once was, valued by units: its value over the last 90 days,
 * worked out by the server. Transactions alone don't know what the units were worth.
 */
export function ValueHistoryPanel({ account }: { account: Account }) {
  const { fmt } = usePreferences();
  const history = useValueHistory(account.id);
  const { currency: cur, rate, pending } = useShownCurrency(String(account.currency));
  return (
    <Panel
      title="Value history"
      actions={<span className={styles.meta}>{`${cur}, ${HISTORY_DAYS} days`}</span>}
    >
      <PanelState
        query={{ ...history, data: pending ? undefined : history.data }}
        skeleton={<Skeleton height={220} />}
        empty={({ points }) =>
          points.length < 2 ? (
            <EmptyState
              compact
              title="The history starts today"
              description={`The value is ${fmt.money(toNumber(account.balance) * rate, cur)}. Come back tomorrow for the first change.`}
            />
          ) : null
        }
      >
        {({ points }) => (
          <div className={styles.stack}>
            <HistoryChart
              title="Value"
              currency={cur}
              points={points.map((p) => ({ day: p.day, value: toNumber(p.value) * rate }))}
            />
          </div>
        )}
      </PanelState>
    </Panel>
  );
}

/** How fresh the prices are, and the button that fetches new ones. */
function UnitActions({ account }: { account: Account }) {
  const { fmt } = usePreferences();
  const refresh = useRefreshPrices(account);
  const { data } = useHoldings(account.id);
  const unpriced = data?.holdings.filter((h) => h.price_source === PriceSourceType.Cost) ?? [];
  return (
    <div className={`${styles.pad} ${styles.stack}`}>
      {unpriced.length ? (
        <Notice kind={NoticeKind.Warn}>
          There is no market price for {unpriced.map((h) => h.name).join(', ')} yet. The balance
          uses what you paid on average.
        </Notice>
      ) : account.price_old && account.price_day ? (
        <Notice kind={NoticeKind.Warn}>
          No new price since {fmt.date(account.price_day, DateStyle.Medium)}. The balance uses the
          last one we have.
        </Notice>
      ) : null}
      {account.price_day ? (
        <div className={styles.actionsRow}>
          <Button
            icon={<RefreshCw aria-hidden />}
            loading={refresh.isPending}
            onClick={() => refresh.mutate()}
          >
            Refresh prices
          </Button>
        </div>
      ) : null}
    </div>
  );
}

/** End-of-day balance over the last 90 days, rebuilt from the account's transactions. */
export function HistoryPanel({ account }: { account: Account }) {
  const { fmt } = usePreferences();
  const txs = useHistoryTransactions(account.id);
  const { currency: cur, rate, pending } = useShownCurrency(String(account.currency));
  return (
    <Panel
      title="Balance history"
      actions={<span className={styles.meta}>{`${cur}, ${HISTORY_DAYS} days`}</span>}
    >
      <PanelState
        query={{ ...txs, data: pending ? undefined : txs.data }}
        skeleton={<Skeleton height={220} />}
        empty={(page) =>
          page.data.length === 0 ? (
            <EmptyState
              compact
              title="No movement in 90 days"
              description={`The balance has been ${fmt.money(toNumber(account.balance) * rate, cur)} throughout.`}
            />
          ) : null
        }
      >
        {(page) => {
          const h = balanceHistory(
            account.balance,
            page.data,
            historyStart(),
            new Date(),
            page.pagination.has_more
          );
          return (
            <div className={styles.stack}>
              <HistoryChart
                title="Balance"
                currency={cur}
                points={h.points.map((p) => ({ day: p.day, value: p.balance * rate }))}
              />
              {!h.complete ? (
                <p className={styles.note}>
                  Too many transactions to load; the line starts at the oldest one shown.
                </p>
              ) : null}
            </div>
          );
        }}
      </PanelState>
    </Panel>
  );
}

/** What feeds the account, and its sync action. */
export function ProviderPanel({
  account,
  provider,
}: {
  account: Account;
  provider: ProviderState;
}) {
  const { fmt } = usePreferences();
  const dialogs = useAccountDialogs();
  const sync = useAccountSync(account, provider);
  const [confirm, setConfirm] = useState(false);
  const disconnect = useDisconnect(account);
  const renew = useConnectBank();
  const archived = isArchived(account);
  const expiresAt = provider.consentExpiresAt;
  const lapsed = !!expiresAt && consentLapsed(expiresAt);
  const renewable = provider.reconnectDue && !!expiresAt && !archived;

  if (provider.kind === ProviderKind.None) {
    return (
      <Panel title="Provider">
        <EmptyState
          compact
          title="Manual ledger"
          description={
            provider.connectable
              ? isInvestmentType(account.account_type)
                ? 'Connect a provider to sync the value, or enter your units and let it follow the market price.'
                : 'Connect a provider to sync the balance and transactions.'
              : archived
                ? 'Unarchive the account to connect a provider.'
                : `${typeMeta(account.account_type).label} accounts are kept by hand.`
          }
          action={
            provider.connectable ? (
              <>
                <Button icon={<Link2 aria-hidden />} onClick={() => dialogs.openConnect(account)}>
                  Connect provider
                </Button>
                {isInvestmentType(account.account_type) ? (
                  <Button
                    icon={<Layers aria-hidden />}
                    onClick={() => dialogs.openStartUnits(account)}
                  >
                    Value by units
                  </Button>
                ) : null}
              </>
            ) : undefined
          }
        />
      </Panel>
    );
  }
  return (
    <Panel title="Provider" actions={<span className={styles.meta}>{provider.name}</span>}>
      <div className={styles.stack}>
        <StatGroup label="Provider">
          <Stat
            label="Status"
            value={
              provider.reconnect
                ? RECONNECT_STATUS[provider.reconnect]
                : provider.linked
                  ? 'Connected'
                  : 'Pick an account'
            }
          />
          <Stat
            label="Last sync"
            value={provider.lastSyncAt ? fmt.relative(provider.lastSyncAt) : 'Not yet'}
          />
          {expiresAt ? (
            <Stat
              label={lapsed ? 'Access ended' : 'Access until'}
              value={fmt.date(expiresAt, DateStyle.Medium)}
            />
          ) : null}
        </StatGroup>
        {provider.reconnect ? (
          <Notice kind={NoticeKind.Info}>
            {provider.reconnect === ReconnectReason.Expired
              ? 'The bank asks you to confirm access again. '
              : ''}
            Reconnect to sync again. Transactions you already imported stay marked as imported.
          </Notice>
        ) : null}
        {renewable ? (
          <Notice kind={NoticeKind.Warn}>
            {lapsed
              ? 'Bank access has ended. Reconnect to keep syncing.'
              : `Reconnect before ${fmt.date(expiresAt, DateStyle.Medium)} to keep syncing.`}{' '}
            Transactions you already imported stay marked as imported.
          </Notice>
        ) : null}
        {provider.kind === ProviderKind.Bank && !provider.linked && !provider.reconnect ? (
          <LinkBankAccount providerId={provider.id} />
        ) : null}
        {archived ? <Notice kind={NoticeKind.Info}>Archived accounts cannot sync.</Notice> : null}
        <div className={styles.actionsRow}>
          {provider.reconnect && !archived ? (
            <Button
              variant={ButtonVariant.Primary}
              icon={<Link2 aria-hidden />}
              onClick={() => dialogs.openConnect(account)}
            >
              Reconnect
            </Button>
          ) : null}
          {renewable ? (
            <Button
              variant={ButtonVariant.Primary}
              icon={<Link2 aria-hidden />}
              loading={renew.isPending}
              onClick={() => renew.mutate(account.id)}
            >
              Reconnect
            </Button>
          ) : null}
          {sync?.runRange ? (
            <SyncRangeButton
              variant={renewable ? ButtonVariant.Secondary : ButtonVariant.Primary}
              label={sync.label}
              name={account.name}
              loading={sync.pending}
              onSync={sync.runRange}
            />
          ) : sync ? (
            <Button
              variant={ButtonVariant.Primary}
              icon={<RefreshCw aria-hidden />}
              loading={sync.pending}
              onClick={sync.run}
            >
              {sync.label}
            </Button>
          ) : null}
          {provider.reconnect ? null : (
            <Button
              variant={ButtonVariant.Ghost}
              icon={<Unplug aria-hidden />}
              onClick={() => setConfirm(true)}
            >
              Disconnect
            </Button>
          )}
        </div>
      </div>
      <ConfirmDialog
        open={confirm}
        onOpenChange={setConfirm}
        title={`Disconnect ${provider.name}?`}
        confirmLabel="Disconnect"
        onConfirm={() => disconnect.mutateAsync(provider.id ?? '')}
      >
        <p className={styles.confirmText}>
          {account.name} stops syncing. Its transactions stay; you can connect again later.
        </p>
      </ConfirmDialog>
    </Panel>
  );
}

/** After TrueLayer: choose which of the bank's accounts feeds this one. */
function LinkBankAccount({ providerId }: { providerId: string | null }) {
  const external = useExternalAccounts(providerId, true);
  const link = useLinkBankAccount(providerId);
  const [picked, setPicked] = useState<string | undefined>(undefined);
  return (
    <PanelState
      query={external}
      skeleton={<Skeleton height={36} />}
      empty={(list) =>
        list.length === 0 ? (
          <EmptyState
            compact
            title="The bank returned no accounts"
            description="Disconnect and connect again."
          />
        ) : null
      }
    >
      {(list) => (
        <div className={styles.linkRow}>
          <Field label="Bank account" required>
            <Select
              value={picked}
              onValueChange={setPicked}
              placeholder="Pick the bank account"
              options={list.map((x) => ({
                value: x.account_id,
                label: `${x.account_name} (${x.currency}${x.account_number ? `, ${x.account_number.slice(-4)}` : ''})`,
              }))}
            />
          </Field>
          <Button
            disabled={!picked}
            loading={link.isPending}
            onClick={() => picked && link.mutate(picked)}
          >
            Link
          </Button>
        </div>
      )}
    </PanelState>
  );
}

/** Ledger against the provider: the bank's live balance, or the last portfolio sync. */
export function DriftPanel({ account, provider }: { account: Account; provider: ProviderState }) {
  const bank = useBankBalance(
    provider.kind === ProviderKind.Bank && provider.linked ? provider.id : null
  );
  const portfolio = useLatestPortfolioSync(account.id, provider.kind === ProviderKind.Investment);
  const cur = String(account.currency);

  if (provider.kind === ProviderKind.Bank && provider.linked) {
    return (
      <Panel title="Drift" actions={<span className={styles.meta}>Ledger vs bank</span>}>
        <PanelState query={combineQueries(bank)} skeleton={<Skeleton lines={3} />}>
          {([b]) => <BankDrift bank={b} currency={cur} />}
        </PanelState>
      </Panel>
    );
  }
  if (provider.kind === ProviderKind.Investment) {
    return (
      <Panel title="Drift" actions={<span className={styles.meta}>Last portfolio sync</span>}>
        <PanelState
          query={portfolio}
          skeleton={<Skeleton lines={3} />}
          empty={(job) =>
            !job ? (
              <EmptyState
                compact
                title="No sync yet"
                description="Sync the portfolio to compare against Trading 212."
              />
            ) : null
          }
        >
          {(job) => {
            const d = job ? portfolioDrift(job.result, account.id) : null;
            if (!d) return null;
            const link = <Link to={`/jobs/portfolio-sync/${job?.job_id ?? ''}`}>View sync</Link>;
            // A failed sync compared nothing, so there are no figures to show.
            if (d.error)
              return (
                <>
                  <Notice>{d.error}</Notice>
                  <p className={styles.note}>{link}</p>
                </>
              );
            return (
              <>
                <div className={styles.stack}>
                  <DriftFigures
                    drift={d}
                    currency={cur}
                    externalLabel="Broker value"
                    ledgerLabel="Ledger before"
                  />
                  <Badge tone={Tone.Pos}>In sync</Badge>
                </div>
                <p className={styles.note}>
                  {d.inSync
                    ? 'No adjustment was needed.'
                    : 'The difference was booked as an adjustment.'}{' '}
                  {link}
                </p>
              </>
            );
          }}
        </PanelState>
      </Panel>
    );
  }
  return (
    <Panel title="Drift">
      <EmptyState
        compact
        title="Nothing to compare"
        description="Drift compares the ledger with a connected bank or brokerage. This account has neither linked."
      />
    </Panel>
  );
}

export function DetailError({ error, onRetry }: { error: unknown; onRetry: () => void }) {
  return (
    <Panel>
      <ErrorState error={error} title="Couldn't load this account" onRetry={onRetry} />
      <div className={styles.pad}>
        <Link to="/accounts">Back to accounts</Link>
      </div>
    </Panel>
  );
}
