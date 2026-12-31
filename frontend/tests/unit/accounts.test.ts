import { describe, expect, it } from 'vitest';
import {
  AccountType,
  HoldingKind,
  type Account,
  type AccountsSummary,
  type ConvertedAccount,
} from '@/api/types';
import { SELECTABLE_TYPES } from '@/lib/accountTypes';
import {
  accountSchema,
  accountDefaults,
  buildConnectRequest,
  buildCreateRequest,
  buildUpdateRequest,
  BrokerEnv,
  ValueChoice,
} from '@/features/accounts/forms/accountForm';
import { emptyHolding } from '@/features/accounts/forms/holdingForm';
import {
  accountsDueReconnect,
  accountsNeedingReauth,
  accountsOverview,
  archiveNeedsWarning,
  balanceHistory,
  convertedOf,
  exposure,
  portfolioDrift,
  providerState,
  sortAccounts,
  ProviderKind,
  ReconnectReason,
  SyncAction,
} from '@/features/accounts/lib/accountsModel';
import { bankReturnPath, BankReturn, readBankReturn } from '@/features/accounts/lib/bankConnect';
import { listSchema } from '@/features/accounts/lib/listParams';
import { parseSearch } from '@/lib/urlState';
import { accountFlows } from '@/features/transactions/lib/ledger';

const acct = (
  id: string,
  type: AccountType,
  balance: number,
  extra: Partial<Account> = {}
): Account => ({
  id,
  name: id,
  account_type: type,
  currency: 'EUR' as Account['currency'],
  balance,
  is_active: true,
  created_at: '2026-01-01T00:00:00Z',
  ...extra,
});

/** The account as the summary sends it; `rate` null means the server had no rate. */
const conv = (a: Account, rate: string | null = '1'): ConvertedAccount => ({
  ...a,
  rate,
  converted_balance: rate === null ? null : String(a.balance * Number(rate)),
});

describe('account types', () => {
  it('offers the user-creatable types, no LOAN or DEBT', () => {
    expect(SELECTABLE_TYPES).toEqual([
      AccountType.CHECKING,
      AccountType.SAVINGS,
      AccountType.CREDIT_CARD,
      AccountType.INVESTMENT,
      AccountType.CASH,
      AccountType.GIFT_CARD,
    ]);
    expect(SELECTABLE_TYPES).not.toContain(AccountType.LOAN);
    expect(SELECTABLE_TYPES).not.toContain(AccountType.DEBT);
  });
});

describe('accountsOverview', () => {
  const accounts = [
    conv(acct('b', AccountType.CHECKING, 100)),
    conv(acct('a', AccountType.CHECKING, 50)),
    conv(acct('cc', AccountType.CREDIT_CARD, -40)),
    conv(acct('uk', AccountType.SAVINGS, 80, { currency: 'GBP' as Account['currency'] }), '1.25'),
    conv(acct('old', AccountType.SAVINGS, 10, { archived_at: '2026-01-01T00:00:00Z' })),
  ];
  const summary: AccountsSummary = {
    currency: 'EUR' as Account['currency'],
    net: '220',
    assets: '260',
    liabilities: '-40',
    by_type: [
      { account_type: AccountType.CREDIT_CARD, total: '-40' },
      { account_type: AccountType.SAVINGS, total: '100' },
      { account_type: AccountType.CHECKING, total: '150' },
    ],
    missing_rates: [],
    accounts,
  };

  it('groups active accounts, assets before liabilities, largest balance first', () => {
    const o = accountsOverview(summary);
    expect(o.groups.map((g) => g.type)).toEqual([
      AccountType.CHECKING,
      AccountType.SAVINGS,
      AccountType.CREDIT_CARD,
    ]);
    expect(o.groups[0].accounts.map((a) => a.id)).toEqual(['b', 'a']);
    const named = accountsOverview(summary, 'name');
    expect(named.groups[0].accounts.map((a) => a.id)).toEqual(['a', 'b']);
    expect(o.groups[1].accounts.map((a) => a.id)).toEqual(['uk']);
    expect(o.archived.map((a) => a.id)).toEqual(['old']);
    expect(o.count).toBe(5);
    expect(o.currencies).toEqual(['EUR', 'GBP']);
  });

  it("shows the server's totals instead of adding the accounts up again (#28)", () => {
    const o = accountsOverview({
      ...summary,
      net: '1234.56',
      assets: '1300.06',
      liabilities: '-65.5',
      by_type: [{ account_type: AccountType.CHECKING, total: '999.99' }],
      missing_rates: ['USD' as Account['currency']],
    });
    expect([o.net, o.assets, o.liabilities]).toEqual([1234.56, 1300.06, -65.5]);
    expect(o.groups.map((g) => g.total)).toEqual([999.99]);
    expect(o.missing).toEqual(['USD']);
  });

  it('exposure shares are of assets, or of liabilities for liability types', () => {
    const rows = exposure(accountsOverview(summary));
    const chk = rows.find((r) => r.type === AccountType.CHECKING);
    const cc = rows.find((r) => r.type === AccountType.CREDIT_CARD);
    expect(chk?.share).toBeCloseTo((150 / 260) * 100);
    expect(cc?.share).toBeCloseTo(100);
    expect(chk?.width).toBe(1);
  });

  it('convertedOf has no figures without a rate or before the summary is in', () => {
    expect(convertedOf(accounts[3])).toEqual({ value: 100, rate: 1.25 });
    const none = { value: null, rate: null };
    expect(convertedOf(conv(acct('us', AccountType.CASH, 5), null))).toEqual(none);
    expect(convertedOf(undefined)).toEqual(none);
  });
});

describe('sortAccounts (#93)', () => {
  const cur = (c: string) => ({ currency: c as Account['currency'] });
  const ids = (list: ConvertedAccount[]) => list.map((a) => a.id);

  it('ranks mixed currencies by converted balance, not by the raw number', () => {
    const list = [
      conv(acct('inr', AccountType.SAVINGS, 9000, cur('INR')), '0.01'), // 90 EUR
      conv(acct('eur', AccountType.SAVINGS, 95)),
      conv(acct('gbp', AccountType.SAVINGS, 80, cur('GBP')), '1.25'), // 100 EUR
      conv(acct('overdrawn', AccountType.SAVINGS, -500)),
    ];
    expect(ids(sortAccounts(list, 'balance'))).toEqual(['gbp', 'eur', 'inr', 'overdrawn']);
  });

  it('puts the most owed first for liabilities', () => {
    const list = [
      conv(acct('in credit', AccountType.CREDIT_CARD, 20)),
      conv(acct('small', AccountType.CREDIT_CARD, -10)),
      conv(acct('big', AccountType.CREDIT_CARD, -900)),
    ];
    expect(ids(sortAccounts(list, 'balance'))).toEqual(['big', 'small', 'in credit']);
  });

  it('puts accounts without a rate last, by name', () => {
    const list = [
      conv(acct('z', AccountType.SAVINGS, 1e6, cur('INR')), null),
      conv(acct('y', AccountType.SAVINGS, 5e6, cur('INR')), null),
      conv(acct('minus', AccountType.SAVINGS, -5)),
      conv(acct('plus', AccountType.SAVINGS, 5)),
    ];
    expect(ids(sortAccounts(list, 'balance'))).toEqual(['plus', 'minus', 'y', 'z']);
  });

  it('sorts by creation date newest first, and by name on ties', () => {
    const at = (created_at: string) => ({ created_at });
    const list = [
      conv(acct('old', AccountType.SAVINGS, 1, at('2025-01-01T00:00:00Z'))),
      conv(acct('b', AccountType.SAVINGS, 2, at('2026-05-01T00:00:00Z'))),
      conv(acct('a', AccountType.SAVINGS, 3, at('2026-05-01T00:00:00Z'))),
    ];
    expect(ids(sortAccounts(list, 'created'))).toEqual(['a', 'b', 'old']);
  });

  it('defaults to balance in the URL, also for an unknown value', () => {
    expect(parseSearch(listSchema, new URLSearchParams()).sort).toBe('balance');
    expect(parseSearch(listSchema, new URLSearchParams('sort=size')).sort).toBe('balance');
    expect(parseSearch(listSchema, new URLSearchParams('sort=created')).sort).toBe('created');
  });
});

describe('providerState', () => {
  const bank = {
    id: 'p1',
    account_id: 'chk',
    is_active: true,
    last_sync_at: null,
    external_account_id: 'ext',
    disconnected_at: null,
    consent_expires_at: null,
    reconnect_due: false,
  };
  const broker = { id: 'p2', account_id: 'inv', is_active: true };

  it('keeps a disconnected or expired bank connection visible with reconnect (#141)', () => {
    const chk = acct('chk', AccountType.CHECKING, 0);
    const off = providerState(
      chk,
      [{ ...bank, is_active: false, disconnected_at: '2026-12-21T10:00:00Z' }],
      []
    );
    expect(off.kind).toBe(ProviderKind.Bank);
    expect(off.id).toBe('p1');
    expect(off.reconnect).toBe(ReconnectReason.Disconnected);
    expect(off.linked).toBe(false);
    expect(off.sync).toBeNull();
    expect(off.connectable).toBe(false);

    const expired = providerState(chk, [{ ...bank, is_active: false }], []);
    expect(expired.reconnect).toBe(ReconnectReason.Expired);
    expect(expired.sync).toBeNull();

    expect(providerState(chk, [bank], []).reconnect).toBeNull();
  });

  it('offers an early reconnect while a bank whose consent lapses soon keeps syncing (#169)', () => {
    const chk = acct('chk', AccountType.CHECKING, 0);
    const at = '2026-12-31T10:00:00Z';
    const due = providerState(chk, [{ ...bank, consent_expires_at: at, reconnect_due: true }], []);
    expect(due).toMatchObject({
      reconnectDue: true,
      consentExpiresAt: at,
      reconnect: null,
      sync: SyncAction.Bank,
    });
    const later = providerState(chk, [{ ...bank, consent_expires_at: at }], []);
    expect(later).toMatchObject({ reconnectDue: false, consentExpiresAt: at });
    const gone = providerState(chk, [{ ...bank, is_active: false, consent_expires_at: at }], []);
    expect(gone.consentExpiresAt).toBeNull();
  });

  it('bank sync only for a linked bank-type account', () => {
    const s = providerState(acct('chk', AccountType.CHECKING, 0), [bank], []);
    expect(s.kind).toBe(ProviderKind.Bank);
    expect(s.sync).toBe(SyncAction.Bank);
    expect(s.sync).toBe('Sync bank');
    const unlinked = providerState(
      acct('chk', AccountType.CHECKING, 0),
      [{ ...bank, external_account_id: null }],
      []
    );
    expect(unlinked.linked).toBe(false);
    expect(unlinked.sync).toBeNull();
  });

  it('portfolio sync only for investment accounts', () => {
    expect(providerState(acct('inv', AccountType.INVESTMENT, 0), [], [broker]).sync).toBe(
      'Sync portfolio'
    );
    // A bank record on an investment account does not count.
    const odd = providerState(
      acct('inv', AccountType.INVESTMENT, 0),
      [{ ...bank, account_id: 'inv' }],
      []
    );
    expect(odd.kind).toBe(ProviderKind.None);
  });

  it('archived accounts never sync or connect', () => {
    const archived = { archived_at: '2026-01-01T00:00:00Z' };
    expect(
      providerState(acct('inv', AccountType.INVESTMENT, 0, archived), [], [broker]).sync
    ).toBeNull();
    expect(providerState(acct('x', AccountType.CHECKING, 0, archived), [], []).connectable).toBe(
      false
    );
  });

  it('only bank and investment types are connectable', () => {
    expect(providerState(acct('x', AccountType.SAVINGS, 0), [], []).connectable).toBe(true);
    expect(providerState(acct('x', AccountType.CASH, 0), [], []).connectable).toBe(false);
    expect(providerState(acct('x', AccountType.DEBT, 0), [], []).connectable).toBe(false);
  });
});

describe('archiveNeedsWarning', () => {
  it('warns for any non-zero balance', () => {
    expect(archiveNeedsWarning({ balance: 0 })).toBe(false);
    expect(archiveNeedsWarning({ balance: 0.001 })).toBe(false);
    expect(archiveNeedsWarning({ balance: -12 })).toBe(true);
    expect(archiveNeedsWarning({ balance: 3.5 })).toBe(true);
  });
});

describe('balanceHistory', () => {
  const now = new Date(2026, 8, 10, 12);
  const start = new Date(2026, 8, 7);

  it('walks back from the current balance, one point per day', () => {
    const txs = [
      { date: new Date(2026, 8, 9, 10).toISOString(), amount: '-20' },
      { date: new Date(2026, 8, 8, 9).toISOString(), amount: '50' },
    ];
    const h = balanceHistory(130, txs, start, now);
    expect(h.points).toEqual([
      { day: '2026-09-07', balance: 100 },
      { day: '2026-09-08', balance: 150 },
      { day: '2026-09-09', balance: 130 },
      { day: '2026-09-10', balance: 130 },
    ]);
    expect(h.change).toBe(30);
    expect(h.complete).toBe(true);
  });

  it('starts at the oldest loaded day when truncated', () => {
    const txs = [{ date: new Date(2026, 8, 9, 10).toISOString(), amount: '5' }];
    const h = balanceHistory(10, txs, start, now, true);
    expect(h.points[0].day).toBe('2026-09-09');
    expect(h.complete).toBe(false);
  });
});

describe('drift', () => {
  it('portfolio drift reads this account line', () => {
    const report = {
      total_synced: 1,
      total_failed: 0,
      synced_accounts: [
        {
          account_id: 'inv',
          account_name: 'ISA',
          provider_type: 'TRADING_212',
          previous_balance: '1000',
          new_value: '1050',
          adjustment_amount: '50',
          status: 'synced',
        },
      ],
    } as Parameters<typeof portfolioDrift>[0];
    expect(portfolioDrift(report, 'inv')).toMatchObject({
      ledger: 1000,
      external: 1050,
      difference: 50,
      inSync: false,
    });
    expect(portfolioDrift(report, 'other')).toBeNull();
  });
});

describe('account form', () => {
  const base = accountDefaults(undefined, 'EUR');

  it('defaults to checking in the user currency', () => {
    expect(base).toMatchObject({
      account_type: AccountType.CHECKING,
      currency: 'EUR',
      method: ValueChoice.Manual,
    });
    expect(accountDefaults(undefined, 'EUR', AccountType.SAVINGS).account_type).toBe(
      AccountType.SAVINGS
    );
  });

  it('rejects LOAN and a bad opening balance', () => {
    expect(accountSchema.safeParse({ ...base, name: 'x', account_type: 'LOAN' }).success).toBe(
      false
    );
    expect(accountSchema.safeParse({ ...base, name: 'x', initial_balance: 'abc' }).success).toBe(
      false
    );
    expect(accountSchema.safeParse({ ...base, name: ' ' }).success).toBe(false);
    expect(accountSchema.safeParse({ ...base, name: 'x', initial_balance: '-12.5' }).success).toBe(
      true
    );
  });

  it('needs broker keys only when connecting an investment account', () => {
    const inv = {
      ...base,
      name: 'ISA',
      account_type: AccountType.INVESTMENT,
      method: ValueChoice.Synced,
    };
    expect(accountSchema.safeParse(inv).success).toBe(false);
    expect(accountSchema.safeParse({ ...inv, api_key: 'k', api_secret: 's' }).success).toBe(true);
    expect(accountSchema.safeParse({ ...inv, account_type: AccountType.CASH }).success).toBe(true);
  });

  it('builds create, update and connect requests', () => {
    const v = { ...base, name: ' Main ', initial_balance: '0', notes: '' };
    expect(buildCreateRequest(v)).toEqual({
      name: 'Main',
      account_type: AccountType.CHECKING,
      currency: 'EUR',
    });
    expect(buildCreateRequest({ ...v, initial_balance: '25', notes: 'n' })).toMatchObject({
      initial_balance: 25,
      notes: 'n',
    });

    const before = acct('a', AccountType.CHECKING, 0, { name: 'Main', notes: 'old' });
    expect(buildUpdateRequest({ ...v, notes: 'old' }, before)).toEqual({});
    expect(buildUpdateRequest({ ...v, notes: '' }, before)).toEqual({ notes: '' });

    expect(buildConnectRequest(v, 'id')).toBeNull();
    const inv = {
      ...v,
      account_type: AccountType.INVESTMENT,
      method: ValueChoice.Synced,
      api_key: 'k',
      api_secret: 's',
      environment: BrokerEnv.Demo,
    };
    expect(buildConnectRequest(inv, 'id')).toMatchObject({
      key: {
        account_id: 'id',
        provider_type: 'TRADING_212',
        api_key: 'k',
        environment: 'demo',
      },
    });
  });

  it('sends only what the chosen way of setting the value needs (#418)', () => {
    const instrument = {
      symbol: 'NWND',
      exchange: 'US',
      name: 'Northwind Inc',
      kind: HoldingKind.Stock,
      price_currency: 'USD',
    };
    const inv = {
      ...base,
      name: 'Shares',
      account_type: AccountType.INVESTMENT,
      initial_balance: '99',
      holding: { ...emptyHolding, instrument, units: '10', cash: '25' },
    };
    const units = { ...inv, method: ValueChoice.Units };
    expect(accountSchema.safeParse(units).success).toBe(true);
    expect(accountSchema.safeParse({ ...units, holding: emptyHolding }).success).toBe(false);
    expect(buildConnectRequest(units, 'id')).toBeNull();
    const body = buildCreateRequest(units);
    expect(body).not.toHaveProperty('initial_balance');
    expect(body.units).toEqual({ cash: '25', holdings: [{ ...instrument, units: '10' }] });

    const manual = buildCreateRequest(inv);
    expect(manual.initial_balance).toBe(99);
    expect(manual).not.toHaveProperty('units');
    // The choice only counts for an investment account.
    const cash = buildCreateRequest({ ...units, account_type: AccountType.CASH });
    expect(cash.initial_balance).toBe(99);
    expect(cash).not.toHaveProperty('units');
  });
});

describe('bank connect return', () => {
  it('lists accounts whose bank asks to confirm access again (#140)', () => {
    const live = { account_id: 'a', is_active: true, disconnected_at: null };
    const expired = { account_id: 'b', is_active: false, disconnected_at: null };
    const off = { account_id: 'c', is_active: false, disconnected_at: '2026-12-21T10:00:00Z' };
    const archivedExpired = { account_id: 'd', is_active: false, disconnected_at: null };
    const accounts = [
      acct('a', AccountType.CHECKING, 0),
      acct('b', AccountType.CHECKING, 0),
      acct('c', AccountType.CHECKING, 0),
      acct('d', AccountType.CHECKING, 0, { archived_at: '2026-12-01T00:00:00Z' }),
    ];
    expect(
      accountsNeedingReauth([live, expired, off, archivedExpired], accounts).map((a) => a.id)
    ).toEqual(['b']);
    expect(accountsNeedingReauth([live], accounts)).toEqual([]);
  });
  it('lists accounts due an early reconnect, soonest first (#169)', () => {
    const b = (account_id: string, day: number, reconnect_due = true) => ({
      account_id,
      reconnect_due,
      consent_expires_at: `2026-12-${day}T10:00:00Z`,
    });
    const accounts = [
      acct('a', AccountType.CHECKING, 0),
      acct('b', AccountType.CHECKING, 0),
      acct('c', AccountType.CHECKING, 0),
      acct('d', AccountType.CHECKING, 0, { archived_at: '2026-12-01T00:00:00Z' }),
    ];
    const due = accountsDueReconnect(
      [b('a', 31), b('b', 29), b('c', 30, false), b('d', 28)],
      accounts
    );
    expect(due.map((d) => d.account.id)).toEqual(['b', 'a']);
  });

  it('reads the callback outcome', () => {
    expect(readBankReturn('?bank_connected=true').kind).toBe(BankReturn.Connected);
    expect(readBankReturn('?bank_error=denied')).toEqual({
      kind: BankReturn.Failed,
      message: 'denied',
      syncJobId: null,
    });
    expect(readBankReturn('?tab=x').kind).toBe(BankReturn.None);
    expect(bankReturnPath('a1')).toBe('/accounts/a1');
    expect(bankReturnPath(null)).toBe('/accounts');
  });

  it('lands on the catch-up sync after reconnecting an expired bank', () => {
    const r = readBankReturn('?bank_connected=true&bank_sync_job=j9');
    expect(r).toEqual({ kind: BankReturn.Connected, message: null, syncJobId: 'j9' });
    expect(bankReturnPath('a1', r.syncJobId)).toBe('/jobs/bank-sync/j9');
    expect(readBankReturn('?bank_connected=true').syncJobId).toBeNull();
  });
});

describe('accountFlows', () => {
  it('splits money in and out', () => {
    expect(accountFlows([{ amount: '10' }, { amount: -4 }, { amount: '-1.5' }])).toEqual({
      in: 10,
      out: -5.5,
      net: 4.5,
      count: 3,
    });
  });
});
