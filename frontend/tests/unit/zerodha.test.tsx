// @vitest-environment jsdom
/** Zerodha accounts (#425): the form, the way back from its sign-in page, and the account page. */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { MemoryRouter, useLocation } from 'react-router-dom';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  AccountType,
  HoldingKind,
  InvestmentProviderType,
  PriceSourceType,
  ValueMethod,
  ZerodhaProduct,
  type Account,
  type AccountHoldings,
  type InvestmentProvider,
} from '@/api/types';
import { AccountDialogsProvider } from '@/features/accounts/components/AccountDialogsProvider';
import { ConnectDialog } from '@/features/accounts/components/ConnectDialog';
import { UnitPanels } from '@/features/accounts/components/UnitPanels';
import {
  accountDefaults,
  accountSchema,
  brokerDefaults,
  brokerSchema,
  buildConnectRequest,
  buildCreateRequest,
  ValueChoice,
} from '@/features/accounts/forms/accountForm';
import { useZerodhaReturn } from '@/features/accounts/hooks/useZerodhaReturn';
import { providerState } from '@/features/accounts/lib/accountsModel';
import { zerodhaLinks } from '@/features/accounts/lib/brokers';
import { priceLine } from '@/features/accounts/lib/unitsModel';
import { readZerodhaReturn, withoutZerodhaReturn } from '@/features/accounts/lib/zerodhaConnect';
import { providerLinks } from '@/features/dashboard/lib/dashboardModel';
import { createFormatters } from '@/lib/format';
import { toast, TooltipProvider } from '@/ui';

const h = vi.hoisted(() => ({
  providers: [] as unknown[],
  holdings: {} as object,
  signIn: vi.fn(),
}));

vi.mock('@/api/investmentProviders', async (orig) => ({
  ...(await orig<object>()),
  listProviders: () => Promise.resolve(h.providers),
  startZerodhaSignIn: h.signIn,
}));
vi.mock('@/api/bankProviders', async (orig) => ({
  ...(await orig<object>()),
  listProviders: () => Promise.resolve([]),
}));
vi.mock('@/api/accounts', async (orig) => ({
  ...(await orig<object>()),
  getAccounts: () => Promise.resolve([]),
}));
vi.mock('@/api/holdings', async (orig) => ({
  ...(await orig<object>()),
  getHoldings: () => Promise.resolve(h.holdings),
}));
vi.mock('@/lib/preferences', async (orig) => ({
  ...(await orig<object>()),
  usePreferences: () => ({
    prefs: { default_currency: 'EUR' },
    fmt: createFormatters({ currency: 'EUR' }),
  }),
}));

const account = {
  id: 'kite',
  name: 'Shares',
  account_type: AccountType.INVESTMENT,
  currency: 'INR',
  balance: 1000,
  value_method: ValueMethod.Units,
} as unknown as Account;

const linked = (signed_in: boolean, product = ZerodhaProduct.Kite, account_id = 'kite') =>
  ({
    id: `p-${account_id}`,
    account_id,
    provider_type: InvestmentProviderType.ZERODHA,
    is_active: true,
    zerodha: { product, units_read_at: '2026-12-30T10:00:00Z', read_problem: null, signed_in },
  }) as InvestmentProvider;

const holdings = (synced: boolean) =>
  ({
    method: ValueMethod.Units,
    currency: 'INR',
    total: '1000.00',
    cash: '0.00',
    holdings: [
      {
        id: 'h1',
        symbol: 'INE062A01020',
        exchange: 'NSE',
        name: 'SBIN',
        kind: HoldingKind.Stock,
        units: '10',
        price: '100',
        price_currency: 'INR',
        price_day: '2026-12-30',
        price_source: PriceSourceType.IndiaExchanges,
        price_old: false,
        price_error: null,
        value: '1000.00',
        average_price: '80.5',
      },
    ],
    changes: [],
    vests: [],
    has_price_key: false,
    synced_from: synced ? InvestmentProviderType.ZERODHA : null,
  }) as unknown as AccountHoldings;

function show(ui: React.ReactElement, at = '/') {
  render(
    <QueryClientProvider
      client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}
    >
      <TooltipProvider>
        <MemoryRouter initialEntries={[at]}>
          <AccountDialogsProvider>{ui}</AccountDialogsProvider>
        </MemoryRouter>
      </TooltipProvider>
    </QueryClientProvider>
  );
}

const assign = vi.fn();
beforeAll(() => {
  document.documentElement.classList.add('rm');
  vi.stubGlobal('location', { ...window.location, origin: 'https://moc.example', assign });
  Element.prototype.scrollIntoView = () => undefined;
});
beforeEach(() => {
  h.providers = [];
  h.signIn.mockReset();
  assign.mockReset();
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe('the form', () => {
  const zerodha = brokerDefaults(InvestmentProviderType.ZERODHA);
  const issues = (v: object) =>
    brokerSchema.safeParse({ ...zerodha, ...v }).error?.issues.map((i) => i.path[0]) ?? [];

  it('needs the key once, and both parts of it', () => {
    expect(issues({})).toEqual(['api_key', 'api_secret']);
    const links = { hasKey: true, taken: [ZerodhaProduct.Coin] };
    expect(issues({ links })).toEqual([]);
    expect(issues({ links, api_key: 'k' })).toEqual(['api_secret']);
    expect(issues({ links, product: ZerodhaProduct.Coin })).toEqual(['product']);
  });

  it('knows the stored key and the products in use from the connections', () => {
    expect(zerodhaLinks(undefined)).toEqual({ hasKey: false, taken: [] });
    expect(zerodhaLinks([{}, linked(false)])).toEqual({
      hasKey: true,
      taken: [ZerodhaProduct.Kite],
    });
  });

  it('creates the account in INR and asks to sign in', () => {
    const v = {
      ...accountDefaults(undefined, 'EUR', AccountType.INVESTMENT),
      name: 'Funds',
      method: ValueChoice.Synced,
      provider: InvestmentProviderType.ZERODHA,
      product: ZerodhaProduct.Coin,
      api_key: ' k ',
      api_secret: 's',
    };
    expect(accountSchema.safeParse(v).success).toBe(true);
    expect(buildCreateRequest(v).currency).toBe('INR');
    expect(buildConnectRequest(v, 'id')).toEqual({
      zerodha: { account_id: 'id', product: 'COIN', api_key: 'k', api_secret: 's' },
    });
    const kept = buildConnectRequest({ ...v, api_key: '', api_secret: '' }, 'id');
    expect(kept).toEqual({ zerodha: { account_id: 'id', product: 'COIN' } });
    expect(buildCreateRequest({ ...v, method: ValueChoice.Manual }).currency).toBe('EUR');
  });
});

describe('the connect dialog', () => {
  it('shows the redirect URL and leaves for the sign-in page', async () => {
    h.signIn.mockResolvedValue({ login_url: 'https://kite.zerodha.com/connect/login?v=3' });
    show(
      <ConnectDialog
        open
        onOpenChange={() => undefined}
        account={{ ...account, value_method: ValueMethod.Ledger }}
      />
    );
    screen.getByText(/\/investment-providers\/zerodha\/callback$/);
    fireEvent.change(screen.getByLabelText(/API key/), { target: { value: 'k' } });
    fireEvent.change(screen.getByLabelText(/API secret/), { target: { value: 's' } });
    fireEvent.click(screen.getByRole('button', { name: 'Continue to Zerodha' }));
    await waitFor(() =>
      expect(assign).toHaveBeenCalledWith('https://kite.zerodha.com/connect/login?v=3')
    );
    expect(h.signIn).toHaveBeenCalledWith({
      account_id: 'kite',
      product: 'KITE',
      api_key: 'k',
      api_secret: 's',
    });
  });

  it('does not ask for the key again for the second account', async () => {
    h.providers = [linked(true, ZerodhaProduct.Coin, 'coin')];
    h.signIn.mockResolvedValue({ login_url: null });
    const close = vi.fn();
    show(<ConnectDialog open onOpenChange={close} account={account} />);
    await screen.findByText(/API key you entered before/);
    expect(screen.queryByLabelText(/API key/)).toBeNull();
    screen.getByText(/replaced by what Zerodha says/);
    fireEvent.click(screen.getByRole('button', { name: 'Continue to Zerodha' }));
    await waitFor(() => expect(close).toHaveBeenCalledWith(false));
    expect(assign).not.toHaveBeenCalled();
  });
});

describe('the way back', () => {
  it('has words for every outcome', () => {
    expect(readZerodhaReturn('?x=1')).toBeNull();
    expect(readZerodhaReturn('?zerodha=connected')?.ok).toBe(true);
    const failures = [
      'not_read',
      'cancelled',
      'expired',
      'key_refused',
      'other_client',
      'duplicate',
      'unavailable',
      'failed',
    ].map((o) => readZerodhaReturn(`?zerodha=${o}`));
    expect(failures.every((f) => f && !f.ok)).toBe(true);
    expect(new Set(failures.map((f) => f?.description)).size).toBe(failures.length);
    expect(withoutZerodhaReturn('?zerodha=connected&days=30')).toBe('?days=30');
    expect(withoutZerodhaReturn('?zerodha=connected')).toBe('');
  });

  it('says how it ended once and tidies the address', async () => {
    const good = vi.spyOn(toast, 'success');
    function Shell() {
      useZerodhaReturn();
      const { pathname, search } = useLocation();
      return <output>{pathname + search}</output>;
    }
    show(<Shell />, '/accounts/kite?zerodha=connected');
    await waitFor(() => expect(screen.getByRole('status').textContent).toBe('/accounts/kite'));
    expect(good).toHaveBeenCalledTimes(1);
  });
});

describe('the account page', () => {
  const panels = (provider: InvestmentProvider | null) =>
    show(
      <UnitPanels
        account={account}
        provider={providerState(account, [], provider ? [provider] : [])}
      />
    );

  it('keeps the units read-only and offers to sign in when the session ended', async () => {
    h.holdings = holdings(true);
    h.signIn.mockResolvedValue({ login_url: 'https://kite.zerodha.com/x' });
    panels(linked(false));
    await screen.findByText('SBIN');
    screen.getByText('Zerodha Kite');
    screen.getByText(/Paid .*80\.50 on average/);
    expect(screen.queryByRole('button', { name: 'Add holding' })).toBeNull();
    expect(screen.queryByText('Cash')).toBeNull();
    expect(screen.queryByText('Enter by hand instead')).toBeNull();
    expect(screen.queryByText('Unvested')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Sign in to update units' }));
    await waitFor(() => expect(assign).toHaveBeenCalledWith('https://kite.zerodha.com/x'));
    expect(h.signIn).toHaveBeenCalledWith({ account_id: 'kite' });
  });

  it('reads the units right away while the session lasts', async () => {
    h.holdings = holdings(true);
    h.signIn.mockResolvedValue({ login_url: null });
    const good = vi.spyOn(toast, 'success');
    panels(linked(true));
    fireEvent.click(await screen.findByRole('button', { name: 'Update units' }));
    await waitFor(() => expect(good).toHaveBeenCalledTimes(1));
    expect(assign).not.toHaveBeenCalled();
  });

  it('shows what was left out', () => {
    h.holdings = holdings(true);
    const p = linked(true);
    if (p.zerodha) p.zerodha.read_problem = 'There is no price for ABB.';
    panels(p);
    screen.getByText('There is no price for ABB.');
  });

  it('offers Zerodha for units kept by hand', async () => {
    h.holdings = holdings(false);
    panels(null);
    const list = (await screen.findByText('SBIN')).closest('ul') as HTMLElement;
    within(list).getByText('Cash');
    screen.getByRole('button', { name: 'Connect Zerodha' });
    screen.getByRole('button', { name: 'Add holding' });
  });
});

it('says where each price came from', () => {
  const fmt = createFormatters({ currency: 'EUR' });
  const line = (price_source: PriceSourceType) =>
    priceLine({ price_source, price_day: '2026-12-30' }, fmt);
  expect(line(PriceSourceType.Amfi)).toMatch(/^Closing price .*, AMFI$/);
  expect(line(PriceSourceType.Zerodha)).toMatch(/^Last price .*, Zerodha$/);
  expect(line(PriceSourceType.Cost)).toMatch(/^No market price yet/);
});

it('a link on the dashboard asks for a sign-in instead of a sync', () => {
  const links = providerLinks([], [linked(false)], [account]);
  expect(links[0]).toMatchObject({
    providerName: 'Zerodha Kite',
    signInNeeded: true,
    lastSyncAt: '2026-12-30T10:00:00Z',
  });
  expect(providerLinks([], [linked(true)], [account])[0].signInNeeded).toBe(false);
});
