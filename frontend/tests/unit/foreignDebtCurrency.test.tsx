/**
 * What someone else paid in a foreign currency reads in that currency everywhere, with its
 * converted figure (#350). These rows sit on a hidden account that `GET /accounts` leaves out,
 * and here every account the user can see is in euros, so nothing but the row itself says
 * "rupees", nor that a rate is needed. In place of that account they name the payer (#381).
 */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { cleanup, render, renderHook, screen, waitFor, within } from '@testing-library/react';
import type { ReactNode } from 'react';
import { MemoryRouter, Route, Routes } from 'react-router-dom';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { apiClient } from '@/api/client';
import type { Transaction } from '@/api/types';
import { StatusStrip } from '@/app/shell/StatusStrip';
import { monthlySpend } from '@/features/categories/lib/categoriesModel';
import { RecentActivityPanel } from '@/features/dashboard/components/RecentActivityPanel';
import { PersonLedger } from '@/features/transactions/components/ScopedLedger';
import { useLedgerContext } from '@/features/transactions/hooks/useTxQueries';
import { TransactionDetailPage } from '@/features/transactions/pages/TransactionDetailPage';
import { TransactionsPage } from '@/features/transactions/pages/TransactionsPage';
import { TrashPage } from '@/features/trash/pages/TrashPage';
import { TooltipProvider } from '@/ui';

const DATE = new Date().toISOString();
const GOA: Transaction = {
  id: 't1',
  user_id: 'u',
  account_id: 'hidden',
  title: 'Trip to Goa',
  amount: '-20000.00',
  date: DATE,
  debt_metadata: {
    payer_person_id: 'p1',
    payer_person_name: 'Robin',
    currency: 'INR',
    total_cost: '20000.00',
  },
  created_at: '',
  updated_at: '',
};
const CAFE: Transaction = {
  id: 't2',
  user_id: 'u',
  account_id: 'eur',
  title: 'Cafe',
  amount: '-5.00',
  date: DATE,
  created_at: '',
  updated_at: '',
};
const ROWS = [GOA, CAFE];

let rates: Record<string, string>;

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

beforeEach(() => {
  // Figures count up unless motion is reduced.
  document.documentElement.classList.add('rm');
  rates = { INR: '0.01' };
  vi.spyOn(apiClient, 'get').mockImplementation(((url: string) => {
    const reply = (data: unknown, total = 0) =>
      Promise.resolve({ data, headers: { 'x-total-count': String(total) } });
    if (url === '/accounts') return reply([{ id: 'eur', name: 'Everyday', currency: 'EUR' }]);
    if (url === '/exchange-rates/into') return reply({ currency: 'EUR', rates, missing: [] });
    if (url === '/transactions') return reply(ROWS, ROWS.length);
    if (url === '/transactions/t1') return reply(GOA);
    if (url.startsWith('/transactions/')) return reply([{ ...GOA, deleted_at: DATE }], 1);
    return reply([]);
  }) as never);
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  document.documentElement.classList.remove('rm');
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

describe('a foreign expense someone else paid (#350)', () => {
  it('ledger row and day total', async () => {
    render(<TransactionsPage />, { wrapper: wrap('/transactions') });
    await screen.findByRole('button', { name: 'Trip to Goa' });
    const ledger = screen.getByRole('region', { name: 'Ledger' });
    // 20,000 INR at 0.01 is 200 EUR, plus the 5 EUR coffee.
    await waitFor(() =>
      expect(seen(within(ledger).getByRole('heading', { level: 3 }))).toContain('-€205.00')
    );
    expect(seen(ledger)).toContain('-₹20,000.00approx. -€200.00');
    expect(seen(ledger)).not.toContain('€20,000');
  });

  it("the month totals of the payer's own ledger convert it", async () => {
    render(<PersonLedger person={{ id: 'p1', name: 'Robin' }} />, { wrapper: wrap('/people/p1') });
    const totals = await screen.findByLabelText(/, in EUR$/);
    await waitFor(() => expect(seen(totals)).toContain('Money out-€205.00'));
    expect(seen(totals)).not.toContain('No rate');
  });

  it('without a rate it is left out of the totals, never counted as euros', async () => {
    rates = {};
    render(<PersonLedger person={{ id: 'p1', name: 'Robin' }} />, { wrapper: wrap('/people/p1') });
    const totals = await screen.findByLabelText(/, in EUR$/);
    await waitFor(() => expect(seen(totals)).toContain('No rate for INR'));
    expect(seen(totals)).toContain('Money out-€5.00');
  });

  it('detail page', async () => {
    render(
      <Routes>
        <Route path="/transactions/:id" element={<TransactionDetailPage />} />
      </Routes>,
      { wrapper: wrap('/transactions/t1') }
    );
    expect(await screen.findByText(/approx\. -€200\.00 at 0\.0100/)).toBeTruthy();
    const detail = screen.getByRole('article', { name: 'Trip to Goa' });
    expect(seen(detail)).toContain('-₹20,000.00');
    expect(seen(detail)).not.toContain('€20,000');
  });

  it('dashboard recent activity', async () => {
    render(<RecentActivityPanel />, { wrapper: wrap('/dashboard') });
    const row = (await screen.findByRole('link', { name: 'Trip to Goa' })).closest('tr')!;
    await waitFor(() => expect(seen(row)).toContain('-₹20,000.00approx. -€200.00'));
    expect(within(row).getByRole('cell', { name: 'Paid by Robin' })).toBeTruthy();
    expect(seen(row)).not.toContain('Unknown account');
    const cafe = screen.getByRole('link', { name: 'Cafe' }).closest('tr')!;
    expect(within(cafe).getByRole('cell', { name: 'Everyday' })).toBeTruthy();
  });

  it('large spend alert', async () => {
    rates = { INR: '0.03' };
    render(<StatusStrip />, { wrapper: wrap() });
    const alert = await screen.findByRole('link', { name: /Large spend/ });
    await waitFor(() =>
      expect(seen(alert)).toBe('Large spend Trip to Goa -₹20,000.00 approx. -€600.00')
    );
  });

  it('no large spend alert for a small converted amount, nor without a rate (#382)', async () => {
    const strip = async () => {
      const { container } = render(<StatusStrip />, { wrapper: wrap() });
      const asked = () => vi.mocked(apiClient.get).mock.calls.map(([url]) => url);
      await waitFor(() => expect(asked()).toContain('/exchange-rates/into'));
      // Let the rates land and the strip draw them.
      await new Promise((r) => setTimeout(r, 50));
      return container.textContent;
    };
    // 20,000 INR at 0.01 is 200 EUR, under the limit of 500.
    expect(await strip()).not.toContain('Large spend');
    cleanup();
    vi.mocked(apiClient.get).mockClear();
    rates = {};
    expect(await strip()).not.toContain('Large spend');
  });

  it('trash row', async () => {
    render(<TrashPage />, { wrapper: wrap('/trash') });
    const row = await screen.findByRole('listitem', { name: 'Trip to Goa' });
    expect(seen(row)).toContain('-₹20,000.00');
    expect(within(row).getByText('Paid by Robin')).toBeTruthy();
    expect(seen(row)).not.toContain('Unknown account');
  });

  it('category spend converts it', async () => {
    const { result } = renderHook(() => useLedgerContext(ROWS), { wrapper: wrap() });
    await waitFor(() => expect(result.current.rates).not.toBeNull());
    const now = new Date();
    const month = `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, '0')}`;
    expect(monthlySpend(ROWS, [month], result.current).series).toEqual([{ month, total: 205 }]);
  });
});
