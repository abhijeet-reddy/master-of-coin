/**
 * Transactions of an archived account keep that account's name and currency (#225). The
 * default `GET /accounts` leaves archived accounts out, so everything reading the ledger
 * context printed "Unknown account" and counted the pounds as euros. The dashboard's recent
 * activity has its own lookup and had the same fault (#241).
 */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { cleanup, render, renderHook, screen, waitFor, within } from '@testing-library/react';
import type { ReactNode } from 'react';
import { MemoryRouter, Route, Routes } from 'react-router-dom';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { apiClient } from '@/api/client';
import { AccountType, type Account, type Transaction } from '@/api/types';
import { monthlySpend } from '@/features/categories/lib/categoriesModel';
import { RecentActivityPanel } from '@/features/dashboard/components/RecentActivityPanel';
import { AccountLedger } from '@/features/transactions/components/AccountLedger';
import { useLedgerContext } from '@/features/transactions/hooks/useTxQueries';
import { scopedFlows } from '@/features/transactions/lib/ledger';
import { TransactionDetailPage } from '@/features/transactions/pages/TransactionDetailPage';
import { TransactionsPage } from '@/features/transactions/pages/TransactionsPage';
import { TrashPage } from '@/features/trash/pages/TrashPage';
import { TooltipProvider } from '@/ui';

const acct = (id: string, name: string, currency: string, archived = false): Account => ({
  id,
  name,
  account_type: AccountType.CHECKING,
  currency: currency as Account['currency'],
  balance: 0,
  is_active: !archived,
  archived_at: archived ? '2026-09-01T00:00:00Z' : null,
});
const OLD = acct('old', 'Old pounds', 'GBP', true);
// The archived account is the only foreign one, so the rates also depend on finding it.
const ACCOUNTS = [acct('eur', 'Everyday', 'EUR'), OLD];

const DATE = new Date().toISOString();
const tx = (id: string, account_id: string, title: string, amount: string): Transaction => ({
  id,
  user_id: 'u',
  account_id,
  title,
  amount,
  date: DATE,
  created_at: '',
  updated_at: '',
});
const PUB = tx('t1', 'old', 'Pub', '-20.00');
const CAFE = tx('t2', 'eur', 'Cafe', '-5.00');
const ROWS = [PUB, CAFE];

beforeAll(() => {
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    }
  );
});

/** Answers as the server does: archived accounts only when asked for. */
beforeEach(() => {
  vi.spyOn(apiClient, 'get').mockImplementation((async (
    url: string,
    config?: { params?: Record<string, unknown> }
  ) => {
    const reply = (data: unknown, total = 0) =>
      Promise.resolve({ data, headers: { 'x-total-count': String(total) } });
    if (url === '/accounts')
      return reply(
        config?.params?.include_archived ? ACCOUNTS : ACCOUNTS.filter((a) => !a.archived_at)
      );
    if (url.startsWith('/exchange-rates'))
      return reply({ currency: 'EUR', rates: { GBP: '1.25' }, missing: [] });
    if (url === '/transactions/t1') return reply(PUB);
    if (url === '/transactions') {
      const id = config?.params?.account_id;
      const rows = id ? ROWS.filter((t) => t.account_id === id) : ROWS;
      return reply(rows, rows.length);
    }
    if (url.startsWith('/transactions/')) return reply([{ ...PUB, deleted_at: DATE }], 1);
    return reply([]);
  }) as never);
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function wrap(path = '/') {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return function Wrapper({ children }: { children: ReactNode }) {
    return (
      <QueryClientProvider client={client}>
        <TooltipProvider>
          <MemoryRouter initialEntries={[path]}>{children}</MemoryRouter>
        </TooltipProvider>
      </QueryClientProvider>
    );
  };
}

/** Text as seen, without the screen-reader equivalents. */
function seen(el: Element) {
  const copy = el.cloneNode(true) as HTMLElement;
  copy.querySelectorAll('.sr-only').forEach((n) => n.remove());
  return copy.textContent;
}

describe('transactions of an archived account (#225)', () => {
  it('detail page shows the account and its own currency', async () => {
    render(
      <Routes>
        <Route path="/transactions/:id" element={<TransactionDetailPage />} />
      </Routes>,
      { wrapper: wrap('/transactions/t1') }
    );
    const link = await screen.findByRole('link', { name: 'Old pounds' });
    expect(link.getAttribute('href')).toBe('/accounts/old');
    expect(seen(link.parentElement!)).toBe('Old poundsGBP');
    expect(await screen.findByText(/approx\. -€25\.00 at 1\.2500/)).toBeTruthy();
    expect(screen.queryByText('Unknown account')).toBeNull();
  });

  it('ledger row and day total count the pounds as pounds', async () => {
    render(<TransactionsPage />, { wrapper: wrap('/transactions') });
    await screen.findByRole('button', { name: 'Pub' });
    const ledger = screen.getByRole('region', { name: 'Ledger' });
    // 20 GBP at 1.25 EUR per GBP is 25 EUR, plus the 5 EUR coffee.
    await waitFor(() =>
      expect(seen(within(ledger).getByRole('heading', { level: 3 }))).toContain('-€30.00')
    );
    expect(seen(ledger)).toContain('-£20.00');
    expect(seen(ledger)).toContain('Old pounds');
    expect(seen(ledger)).not.toContain('Unknown account');
  });

  it("the account's own ledger still names it", async () => {
    render(<AccountLedger account={OLD} canAdd />, { wrapper: wrap('/accounts/old') });
    await screen.findByRole('button', { name: 'Pub' });
    const ledger = screen.getByRole('region', { name: 'Ledger' });
    expect(seen(ledger)).toContain('-£20.00');
    expect(seen(ledger)).not.toContain('Unknown account');
  });

  it('trash row keeps the name and currency', async () => {
    render(<TrashPage />, { wrapper: wrap('/trash') });
    const row = await screen.findByRole('listitem', { name: 'Pub' });
    await waitFor(() => expect(seen(row)).toContain('Old pounds'));
    expect(seen(row)).toContain('-£20.00');
  });

  it('dashboard recent activity keeps the name, currency and conversion (#241)', async () => {
    render(<RecentActivityPanel />, { wrapper: wrap('/dashboard') });
    const row = (await screen.findByRole('link', { name: 'Pub' })).closest('tr')!;
    expect(seen(row)).toContain('Old pounds');
    expect(seen(row)).toContain('-£20.00');
    expect(seen(row)).not.toContain('Unknown account');
    // Rates load because the archived account is foreign: 20 GBP at 0.8 GBP per EUR.
    await waitFor(() => expect(seen(row)).toContain('€25.00'));
  });

  it('totals built from the ledger context convert it', async () => {
    const { result } = renderHook(() => useLedgerContext(ROWS), { wrapper: wrap() });
    await waitFor(() => expect(result.current.rates).not.toBeNull());
    expect(scopedFlows(ROWS, result.current)).toMatchObject({ out: -30, missing: [] });
    const month = `${new Date().getFullYear()}-${String(new Date().getMonth() + 1).padStart(2, '0')}`;
    expect(monthlySpend(ROWS, [month], result.current).series).toEqual([{ month, total: 30 }]);
  });
});
