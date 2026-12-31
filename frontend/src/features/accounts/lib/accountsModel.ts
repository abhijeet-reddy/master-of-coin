/**
 * Pure derivations behind the accounts pages. No React, no fetching: API
 * shapes in, what a panel renders out.
 */
import type {
  Account,
  AccountsSummary,
  ConvertedAccount,
  InvestmentProvider,
  Transaction,
} from '@/api/types';
import type { BankBalanceResponse, BankProvider, PendingStatus } from '@/api/types/bankProvider';
import type { ZerodhaState } from '@/api/types/investmentProvider';
import type { PortfolioSyncReport } from '@/api/types/portfolioSync';
import { isBankType, isInvestmentType, TYPE_ORDER, typeMeta } from '@/lib/accountTypes';
import { toNumber } from '@/lib/format';
import { ValueMethod } from '@/api/types/holding';
import { connectionName } from './brokers';

const num = (v: string | number | null | undefined) => {
  const n = toNumber(v);
  return Number.isFinite(n) ? n : 0;
};

/** Below this an amount is treated as zero (floating point dust). */
export const EPSILON = 0.005;
export const isZero = (n: number) => Math.abs(n) < EPSILON;

export const isArchived = (a: Pick<Account, 'archived_at'>) => !!a.archived_at;

/* ---------------------------------------------------------------- totals */

export interface Converted {
  /** In the base currency; null when no rate exists. */
  value: number | null;
  /** 1 unit of the account's currency in base; null when no rate exists. */
  rate: number | null;
}

/** The server's conversion of one account; no figures while it is unknown. */
export function convertedOf(
  a: Pick<ConvertedAccount, 'converted_balance' | 'rate'> | undefined
): Converted {
  if (!a || a.converted_balance === null || a.rate === null) return { value: null, rate: null };
  return { value: num(a.converted_balance), rate: num(a.rate) };
}

export const ACCOUNT_SORTS = ['balance', 'created', 'name'] as const;
export type AccountSort = (typeof ACCOUNT_SORTS)[number];

/**
 * `balance`: largest first, compared in the base currency so mixed currencies
 * rank by what they are worth. For liability types "largest" is the most owed.
 * Accounts without a rate cannot be ranked and go last.
 * `created`: newest first. Ties fall back to the name.
 */
export function sortAccounts(
  list: readonly ConvertedAccount[],
  by: AccountSort
): ConvertedAccount[] {
  const byName = (a: Account, b: Account) => a.name.localeCompare(b.name);
  if (by === 'name') return [...list].sort(byName);
  if (by === 'created')
    return [...list].sort(
      (a, b) => Date.parse(b.created_at) - Date.parse(a.created_at) || byName(a, b)
    );
  const size = (a: ConvertedAccount) => {
    const v = convertedOf(a).value;
    if (v === null) return null;
    return typeMeta(a.account_type).liability ? -v : v;
  };
  return list
    .map((account) => ({ account, size: size(account) }))
    .sort((a, b) => {
      if (a.size === null || b.size === null)
        return Number(a.size === null) - Number(b.size === null) || byName(a.account, b.account);
      return b.size - a.size || byName(a.account, b.account);
    })
    .map((x) => x.account);
}

export interface AccountGroup {
  type: string;
  label: string;
  tag: string;
  liability: boolean;
  accounts: ConvertedAccount[];
  /** Sum in base; accounts without a rate are left out. */
  total: number;
}

export interface AccountsOverview {
  groups: AccountGroup[];
  archived: ConvertedAccount[];
  assets: number;
  /** Negative (or zero). */
  liabilities: number;
  net: number;
  /** Every account counted in the totals, archived included (they still count in net worth). */
  count: number;
  currencies: string[];
  /** Currencies without a rate; their accounts are in none of the totals. */
  missing: string[];
}

const rank = (t: string) => {
  const i = TYPE_ORDER.indexOf(t as (typeof TYPE_ORDER)[number]);
  return i === -1 ? TYPE_ORDER.length : i;
};

/**
 * The server's totals beside the accounts they cover: active accounts grouped by type
 * (assets first, then liabilities, in a fixed order) and sorted inside each group;
 * archived ones apart, though the totals count them, as net worth does.
 */
export function accountsOverview(
  s: AccountsSummary,
  sort: AccountSort = 'balance'
): AccountsOverview {
  const active = s.accounts.filter((a) => !isArchived(a));
  const groups: AccountGroup[] = s.by_type
    .map(({ account_type: type, total }) => {
      const meta = typeMeta(type);
      return {
        type,
        label: meta.label,
        tag: meta.tag,
        liability: meta.liability,
        accounts: sortAccounts(
          active.filter((a) => a.account_type === type),
          sort
        ),
        total: num(total),
      };
    })
    .sort((a, b) => Number(a.liability) - Number(b.liability) || rank(a.type) - rank(b.type));

  return {
    groups,
    archived: sortAccounts(s.accounts.filter(isArchived), sort),
    assets: num(s.assets),
    liabilities: num(s.liabilities),
    net: num(s.net),
    count: s.accounts.length,
    currencies: [...new Set(s.accounts.map((a) => String(a.currency)))].sort(),
    missing: s.missing_rates.map(String),
  };
}

export interface ExposureRow {
  type: string;
  label: string;
  tag: string;
  liability: boolean;
  total: number;
  /** Share of total assets (or of total liabilities for liability types), 0..100. */
  share: number;
  /** Bar length relative to the largest |total|, 0..1. */
  width: number;
}

export function exposure(
  o: Pick<AccountsOverview, 'groups' | 'assets' | 'liabilities'>
): ExposureRow[] {
  const max = Math.max(0, ...o.groups.map((g) => Math.abs(g.total)));
  return o.groups.map((g) => {
    const pool = g.liability ? Math.abs(o.liabilities) : o.assets;
    return {
      type: g.type,
      label: g.label,
      tag: g.tag,
      liability: g.liability,
      total: g.total,
      share: pool > 0 ? (Math.abs(g.total) / pool) * 100 : 0,
      width: max > 0 ? Math.abs(g.total) / max : 0,
    };
  });
}

/* ---------------------------------------------------------------- providers */

export enum ProviderKind {
  None = 'none',
  Bank = 'bank',
  Investment = 'investment',
}

export enum SyncAction {
  Bank = 'Sync bank',
  Portfolio = 'Sync portfolio',
}

export interface ProviderState {
  kind: ProviderKind;
  /** Provider record id (for sync, balance, disconnect). */
  id: string | null;
  name: string | null;
  lastSyncAt: string | null;
  /** Bank only: a TrueLayer account has been picked. Brokerages are always linked. */
  linked: boolean;
  /** The sync button, or null when this account cannot sync right now. */
  sync: SyncAction | null;
  /** Whether a provider could be connected (right account type, nothing connected yet). */
  connectable: boolean;
  /**
   * Bank only: the connection is kept but not active, so it needs the normal
   * connect flow again. Null while connected (and for brokerages).
   */
  reconnect: ReconnectReason | null;
  /** Bank only: when the consent lapses, while connected and known. */
  consentExpiresAt: string | null;
  /** Bank only: connected, but the consent lapses soon, so reconnecting is offered early. */
  reconnectDue: boolean;
  /** Zerodha only. Its units are read after a sign-in, so it has no sync button. */
  zerodha: ZerodhaState | null;
}

/** Why a kept bank connection needs reconnecting. */
export enum ReconnectReason {
  /** The user disconnected it. */
  Disconnected = 'disconnected',
  /** The bank's consent ran out. */
  Expired = 'expired',
}

/** Short status for a connection that needs reconnecting. */
export const RECONNECT_STATUS: Record<ReconnectReason, string> = {
  [ReconnectReason.Disconnected]: 'Disconnected',
  [ReconnectReason.Expired]: 'Connection expired',
};

/**
 * Accounts whose bank asked the user to confirm access again (consent expired,
 * not a disconnect the user chose). Syncing, scheduled syncs included, is
 * paused for them until they reconnect. Archived accounts never sync, so they
 * are left out.
 */
export function accountsNeedingReauth<A extends Pick<Account, 'id' | 'archived_at'>>(
  banks: readonly Pick<BankProvider, 'account_id' | 'is_active' | 'disconnected_at'>[],
  accounts: readonly A[]
): A[] {
  const expired = new Set(
    banks.filter((b) => !b.is_active && !b.disconnected_at).map((b) => b.account_id)
  );
  return accounts.filter((a) => expired.has(a.id) && !isArchived(a));
}

/** The consent's end has passed, though no sync has been refused yet. */
export const consentLapsed = (expiresAt: string, now: Date = new Date()) =>
  new Date(expiresAt) <= now;

export interface ExpiringAccount<A> {
  account: A;
  expiresAt: string;
}

/**
 * Accounts still syncing whose bank consent lapses within days (the server
 * decides when, `reconnect_due`), soonest first. Archived accounts are left out.
 */
export function accountsDueReconnect<A extends Pick<Account, 'id' | 'archived_at'>>(
  banks: readonly Pick<BankProvider, 'account_id' | 'reconnect_due' | 'consent_expires_at'>[],
  accounts: readonly A[]
): ExpiringAccount<A>[] {
  const byId = new Map(accounts.map((a) => [a.id, a] as const));
  return banks
    .flatMap((b) => {
      const account = byId.get(b.account_id);
      return b.reconnect_due && b.consent_expires_at && account && !isArchived(account)
        ? [{ account, expiresAt: b.consent_expires_at }]
        : [];
    })
    .sort((a, b) => Date.parse(a.expiresAt) - Date.parse(b.expiresAt));
}

export const BANK_PROVIDER_NAME = 'TrueLayer';

/**
 * What is connected to an account. "Sync bank" only for bank-type accounts with
 * a linked bank account; "Sync portfolio" only for investment accounts with a
 * brokerage. Archived accounts never sync (the server refuses). A disconnected
 * or expired bank connection stays visible with `reconnect` set.
 */
export function providerState(
  account: Pick<Account, 'id' | 'account_type' | 'archived_at' | 'value_method'>,
  banks: readonly Pick<
    BankProvider,
    | 'id'
    | 'account_id'
    | 'is_active'
    | 'last_sync_at'
    | 'external_account_id'
    | 'disconnected_at'
    | 'consent_expires_at'
    | 'reconnect_due'
  >[],
  investments: readonly Pick<
    InvestmentProvider,
    'id' | 'account_id' | 'is_active' | 'provider_type' | 'zerodha'
  >[]
): ProviderState {
  const archived = isArchived(account);
  if (isInvestmentType(account.account_type)) {
    const p = investments.find((i) => i.account_id === account.id && i.is_active);
    if (p) {
      return {
        kind: ProviderKind.Investment,
        id: p.id,
        name: connectionName(p),
        lastSyncAt: p.zerodha?.units_read_at ?? null,
        linked: true,
        sync: archived || p.zerodha ? null : SyncAction.Portfolio,
        connectable: false,
        reconnect: null,
        consentExpiresAt: null,
        reconnectDue: false,
        zerodha: p.zerodha ?? null,
      };
    }
  } else if (isBankType(account.account_type)) {
    // One connection per account; an inactive one is kept (history) and offered for reconnect.
    const p = banks.find((b) => b.account_id === account.id);
    if (p) {
      const linked = p.is_active && !!p.external_account_id;
      return {
        kind: ProviderKind.Bank,
        id: p.id,
        name: BANK_PROVIDER_NAME,
        lastSyncAt: p.last_sync_at,
        linked,
        sync: archived || !linked ? null : SyncAction.Bank,
        connectable: false,
        reconnect: p.is_active
          ? null
          : p.disconnected_at
            ? ReconnectReason.Disconnected
            : ReconnectReason.Expired,
        consentExpiresAt: p.is_active ? p.consent_expires_at : null,
        reconnectDue: p.reconnect_due,
        zerodha: null,
      };
    }
  }
  return {
    kind: ProviderKind.None,
    id: null,
    name: null,
    lastSyncAt: null,
    linked: false,
    sync: null,
    connectable:
      !archived &&
      // Its value comes from its units; a provider would be a second answer.
      account.value_method !== ValueMethod.Units &&
      (isBankType(account.account_type) || isInvestmentType(account.account_type)),
    reconnect: null,
    consentExpiresAt: null,
    reconnectDue: false,
    zerodha: null,
  };
}

/* ---------------------------------------------------------------- archive */

/** Archiving a non-zero balance keeps it in net worth; the confirm says so. */
export const archiveNeedsWarning = (a: Pick<Account, 'balance'>) => !isZero(num(a.balance));

/* ---------------------------------------------------------------- history */

export interface HistoryPoint {
  /** Local `YYYY-MM-DD`. */
  day: string;
  balance: number;
}

export interface BalanceHistory {
  points: HistoryPoint[];
  /** False when the server had more rows than we loaded, so the start is trimmed. */
  complete: boolean;
  change: number;
}

const pad = (n: number) => String(n).padStart(2, '0');
const dayKey = (d: Date) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;

/**
 * End-of-day balances, walking back from today's balance: the balance at the
 * end of day D is today's minus everything dated after D. `txs` must be every
 * transaction on the account since `start` (or the newest ones when
 * `truncated`, in which case the series starts at the oldest one loaded).
 */
export function balanceHistory(
  currentBalance: number | string,
  txs: readonly Pick<Transaction, 'date' | 'amount'>[],
  start: Date,
  now: Date = new Date(),
  truncated = false
): BalanceHistory {
  const dated = txs
    .map((t) => ({ at: new Date(t.date), amount: num(t.amount) }))
    .filter((t) => !Number.isNaN(t.at.getTime()));
  let from = new Date(start.getFullYear(), start.getMonth(), start.getDate());
  if (truncated && dated.length) {
    const oldest = dated.reduce((m, t) => (t.at < m ? t.at : m), dated[0].at);
    const d = new Date(oldest.getFullYear(), oldest.getMonth(), oldest.getDate());
    if (d > from) from = d;
  }
  const today = new Date(now.getFullYear(), now.getMonth(), now.getDate());
  const days: Date[] = [];
  for (let d = new Date(from); d <= today; d.setDate(d.getDate() + 1)) days.push(new Date(d));

  // Newest first; peel off transactions as the cursor walks back past them.
  const sorted = [...dated].sort((a, b) => b.at.getTime() - a.at.getTime());
  let balance = num(currentBalance);
  let i = 0;
  const points: HistoryPoint[] = [];
  for (let k = days.length - 1; k >= 0; k--) {
    const endOfDay = new Date(days[k]);
    endOfDay.setDate(endOfDay.getDate() + 1);
    while (i < sorted.length && sorted[i].at >= endOfDay) {
      balance -= sorted[i].amount;
      i++;
    }
    points.push({ day: dayKey(days[k]), balance });
  }
  points.reverse();
  const change = points.length > 1 ? points[points.length - 1].balance - points[0].balance : 0;
  return { points, complete: !truncated, change };
}

/* ---------------------------------------------------------------- drift */

export interface Drift {
  ledger: number;
  external: number;
  /** external minus ledger: what an adjustment would add. */
  difference: number;
  inSync: boolean;
}

/** Ledger against what the bank says. The server compares, leaving pending payments out (#368). */
export function bankDrift(bank: Pick<BankBalanceResponse, 'current' | 'comparison'>): Drift {
  return {
    ledger: num(bank.comparison.ledger),
    external: num(bank.current),
    difference: num(bank.comparison.difference),
    inSync: bank.comparison.status === 'IN_SYNC',
  };
}

export const paymentCount = (n: number) => `${n} ${n === 1 ? 'payment' : 'payments'}`;

/** The outcome in words. Never "in sync" unless the server is certain. */
export function bankVerdict({
  comparison,
  pending,
}: Pick<BankBalanceResponse, 'comparison' | 'pending'>): string {
  const count = pending.count ?? 0;
  switch (comparison.status) {
    case 'IN_SYNC':
      return count ? `In sync, ${paymentCount(count)} pending` : 'In sync';
    case 'DIFFERENT':
      if (count)
        return 'The ledger and the bank disagree, even without the pending payments. Sync, or look for a missing transaction.';
      return `The ledger and the bank disagree. Sync, or look for a missing transaction.${
        pending.status === 'AVAILABLE'
          ? ''
          : ' A payment the bank still has pending can cause this too.'
      }`;
    case 'UNCERTAIN':
      if (isZero(num(comparison.difference)))
        return "The ledger matches the bank's balance, but the bank doesn't say whether that balance counts the pending payments.";
      return comparison.explained_by_pending
        ? "The pending payments would explain the whole difference, but the bank doesn't say whether its balance counts them."
        : "The bank doesn't say whether its balance counts the pending payments, so they may be part of this difference.";
  }
}

/** Why there is no pending list, or null when there is one. */
export const PENDING_MISSING: Record<PendingStatus, string | null> = {
  AVAILABLE: null,
  UNSUPPORTED: 'This bank does not share pending payments.',
  FAILED: 'Pending payments could not be loaded.',
};

export interface PortfolioDrift extends Drift {
  status: string;
  error: string | null;
}

/** This account's line in a portfolio sync report: ledger before, broker value, adjustment booked. */
export function portfolioDrift(
  report: PortfolioSyncReport | undefined,
  accountId: string
): PortfolioDrift | null {
  const r = report?.synced_accounts.find((s) => s.account_id === accountId);
  if (!r) return null;
  const ledger = num(r.previous_balance);
  const external = num(r.new_value);
  const difference = num(r.adjustment_amount);
  return {
    ledger,
    external,
    difference,
    inSync: isZero(difference),
    status: r.status,
    error: r.error ?? null,
  };
}
