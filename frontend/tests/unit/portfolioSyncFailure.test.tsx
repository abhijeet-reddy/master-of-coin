// @vitest-environment jsdom
/**
 * What the account page says after a failed portfolio sync (#390). Before, a refused account
 * showed its reason under an "In sync" badge, and the toast said it was up to date.
 */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { MemoryRouter } from 'react-router-dom';
import { afterEach, beforeAll, expect, it, vi } from 'vitest';
import type { Account } from '@/api/types';
import { DriftPanel } from '@/features/accounts/components/DetailPanels';
import { useSyncPortfolio } from '@/features/accounts/hooks/useAccountMutations';
import { ProviderKind, type ProviderState } from '@/features/accounts/lib/accountsModel';
import { createFormatters } from '@/lib/format';
import { toast } from '@/ui';

const h = vi.hoisted(() => ({ line: {} as object }));

vi.mock('@/api/investmentProviders', async (orig) => ({
  ...(await orig<object>()),
  startPortfolioSync: () => Promise.resolve({ job_id: 'job-1' }),
  getPortfolioSyncJob: () =>
    Promise.resolve({
      job_id: 'job-1',
      status: 'COMPLETED',
      result: { synced_accounts: [h.line], total_synced: 0, total_failed: 1 },
    }),
}));
vi.mock('@/lib/preferences', async (orig) => ({
  ...(await orig<object>()),
  usePreferences: () => ({
    prefs: { default_currency: 'EUR' },
    fmt: createFormatters({ currency: 'EUR' }),
  }),
}));
vi.mock('@/features/accounts/hooks/useAccountQueries', async (orig) => ({
  ...(await orig<object>()),
  useBankBalance: () => ({}),
  useLatestPortfolioSync: () => ({
    data: {
      job_id: 'job-1',
      result: { synced_accounts: [h.line], total_synced: 0, total_failed: 1 },
    },
    isSuccess: true,
  }),
}));

const REASON = '"Stocks" already syncs from this Trading 212 account.';
const line = { account_id: 'crypto', account_name: 'Crypto', provider_type: 'TRADING_212' };

function show(extra: object) {
  h.line = { ...line, ...extra };
  render(
    <MemoryRouter>
      <DriftPanel
        account={{ id: 'crypto', name: 'Crypto', currency: 'EUR' } as Account}
        provider={{ kind: ProviderKind.Investment } as ProviderState}
      />
    </MemoryRouter>
  );
}

beforeAll(() => document.documentElement.classList.add('rm'));
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

it('shows only the reason when the sync failed', () => {
  show({
    previous_balance: '50.00',
    new_value: '50.00',
    adjustment_amount: '0.00',
    status: 'failed',
    error: REASON,
  });
  expect(screen.getByRole('alert').textContent).toBe(REASON);
  expect(screen.queryByText('In sync')).toBeNull();
  expect(screen.queryByText(/adjustment/)).toBeNull();
  expect(screen.getByRole('link', { name: 'View sync' }).getAttribute('href')).toBe(
    '/jobs/portfolio-sync/job-1'
  );
});

it('still compares the figures after a sync that worked', () => {
  show({
    previous_balance: '50.00',
    new_value: '75.00',
    adjustment_amount: '25.00',
    status: 'synced',
  });
  screen.getByText('In sync');
  screen.getByText(/booked as an adjustment/);
  expect(screen.queryByRole('alert')).toBeNull();
});

function SyncButton() {
  const sync = useSyncPortfolio({ id: 'crypto', name: 'Crypto' } as Account);
  return <button onClick={sync.start}>Sync</button>;
}

function runSync(extra: object) {
  h.line = { ...line, ...extra };
  const good = vi.spyOn(toast, 'success');
  const bad = vi.spyOn(toast, 'error');
  render(
    <QueryClientProvider client={new QueryClient()}>
      <MemoryRouter>
        <SyncButton />
      </MemoryRouter>
    </QueryClientProvider>
  );
  fireEvent.click(screen.getByRole('button', { name: 'Sync' }));
  return { good, bad };
}

it('the toast gives the reason, not "up to date"', async () => {
  const { good, bad } = runSync({ status: 'failed', error: REASON });
  await waitFor(() => expect(bad).toHaveBeenCalledTimes(1));
  expect(bad.mock.calls[0][1]).toMatchObject({ description: REASON });
  expect(good).not.toHaveBeenCalled();
});

it('the toast says up to date after a sync that worked', async () => {
  const { good, bad } = runSync({ status: 'synced' });
  await waitFor(() => expect(good).toHaveBeenCalledTimes(1));
  expect(bad).not.toHaveBeenCalled();
});
