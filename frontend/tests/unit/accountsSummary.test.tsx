import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, within } from '@testing-library/react';
import { MemoryRouter } from 'react-router-dom';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { apiClient } from '@/api/client';
import { AccountsPage } from '@/features/accounts/pages/AccountsPage';
import { TooltipProvider } from '@/ui';

const account = (id: string, currency: string, balance: number, rate: string | null) => ({
  id,
  name: id,
  account_type: 'CHECKING',
  currency,
  balance,
  is_active: true,
  archived_at: null,
  created_at: '2026-01-01T00:00:00Z',
  rate,
  converted_balance: rate === null ? null : String(balance * Number(rate)),
});

/** Totals that no sum over the rows gives, so a figure can only come from the server. */
const summary = {
  currency: 'EUR',
  net: '4321.09',
  assets: '4400.1',
  liabilities: '-79.01',
  by_type: [{ account_type: 'CHECKING', total: '3210.98' }],
  missing_rates: ['USD'],
  accounts: [
    account('Everyday', 'EUR', 10, '1'),
    account('Monzo', 'GBP', 80, '1.25'),
    account('Dollars', 'USD', 60, null),
  ],
};

let asked: string[];

beforeEach(() => {
  asked = [];
  // Reduced motion: the headline figures show at once instead of counting up.
  document.documentElement.classList.add('rm');
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    }
  );
  vi.spyOn(apiClient, 'get').mockImplementation((url: string) => {
    asked.push(url);
    if (url.startsWith('/exchange-rates')) return Promise.reject(new Error('no rates'));
    return Promise.resolve({ data: url === '/accounts/summary' ? summary : [] });
  });
});

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  document.documentElement.classList.remove('rm');
});

describe('accounts page totals (#28)', () => {
  it("shows the server's sums and conversions without reading exchange rates", async () => {
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(
      <QueryClientProvider client={client}>
        <TooltipProvider>
          <MemoryRouter initialEntries={['/accounts']}>
            <AccountsPage />
          </MemoryRouter>
        </TooltipProvider>
      </QueryClientProvider>
    );

    const monzo = await screen.findByRole('article', { name: 'Monzo' });
    expect(within(monzo).getByText('approx. €100.00 at 1.2500')).toBeTruthy();
    const dollars = screen.getByRole('article', { name: 'Dollars' });
    expect(within(dollars).getByText('No USD to EUR rate yet')).toBeTruthy();
    expect(screen.getByText(/No rate for USD; those accounts are left out/)).toBeTruthy();

    const page = document.body.textContent;
    for (const figure of ['4,321.09', '4,400.10', '79.01', '3,210.98'])
      expect(page).toContain(figure);
    expect(asked).toContain('/accounts/summary');
    expect(asked.filter((url) => url.startsWith('/exchange-rates'))).toEqual([]);
  });
});
