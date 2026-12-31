/**
 * Every dashboard section has its own request, skeleton and error, so one slow or failed
 * section never holds up another, and a write refetches only what it changed (#54).
 */

import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, render, renderHook, screen, waitFor, within } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { ReactNode } from 'react';
import { MemoryRouter } from 'react-router-dom';
import { apiClient } from '@/api/client';
import { keys } from '@/api/keys';
import { BudgetHealth, type Account, type Budget } from '@/api/types';
import { DashboardPage } from '@/features/dashboard/pages/DashboardPage';
import { useDeleteBudget } from '@/features/budgets/hooks/useBudgetMutations';
import { useSavePerson } from '@/features/people/hooks/usePeopleMutations';
import { useSaveAccount } from '@/features/accounts/hooks/useAccountMutations';
import { useDeleteTransaction } from '@/features/transactions/hooks/useTxMutations';
import { TooltipProvider } from '@/ui';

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

const budget: Budget = {
  id: 'b1',
  name: 'Food',
  filters: {},
  active_range: {
    id: 'r1',
    budget_id: 'b1',
    limit_amount: '100',
    period: 'MONTHLY',
    start_date: '2026-12-01',
    end_date: '2026-12-31',
  },
  current_spending: '40',
  percentage_used: 40,
  remaining: '60',
  status: BudgetHealth.OnTrack,
  days_left: 4,
  currency: 'EUR',
};

const DATA: Record<string, unknown> = {
  '/analytics/net-worth': { total: '1234.00', currency: 'EUR' },
  '/analytics/category-breakdown': {
    currency: 'EUR',
    categories: [{ category_id: 'c1', category_name: 'Groceries', total: '40', percentage: 100 }],
  },
  '/transactions': [
    { id: 't1', account_id: 'a1', title: 'Corner shop', amount: '-40', date: '2026-12-20' },
  ],
  '/budgets': [budget],
  '/accounts': [{ id: 'a1', name: 'Everyday', account_type: 'CHECKING', currency: 'EUR' }],
};

/** Section title, its request, and text that only its loaded content has. */
const SECTIONS = [
  ['Net worth', '/analytics/net-worth', 'Total net worth'],
  ['Spend by category', '/analytics/category-breakdown', 'Total spend'],
  ['Top spend', '/analytics/category-breakdown', 'Groceries is 100.0% of all spend'],
  ['Budgets', '/budgets', 'Food'],
  ['Recent activity', '/transactions', 'Corner shop'],
] as const;

let requested: string[] = [];

/** Serves DATA; `held` never answers and `broken` fails. */
function serve({ held, broken }: { held?: string; broken?: string } = {}) {
  requested = [];
  vi.spyOn(apiClient, 'get').mockImplementation(((url: string) => {
    requested.push(url);
    if (url === held) return new Promise(() => undefined);
    if (url === broken) return Promise.reject(new Error('down'));
    const data = DATA[url] ?? [];
    return Promise.resolve({ data, headers: { 'x-total-count': '1' } });
  }) as never);
}

let client: QueryClient;

function wrapper({ children }: { children: ReactNode }) {
  return (
    <QueryClientProvider client={client}>
      <TooltipProvider>
        <MemoryRouter>{children}</MemoryRouter>
      </TooltipProvider>
    </QueryClientProvider>
  );
}

const region = (name: string) => within(screen.getByRole('region', { name }));

beforeEach(() => {
  client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe('dashboard sections (#54)', () => {
  it.each([...new Set(SECTIONS.map(([, url]) => url))])(
    'shows every other section while %s is still loading',
    async (held) => {
      serve({ held });
      render(<DashboardPage />, { wrapper });
      for (const [name, url, content] of SECTIONS) {
        if (url !== held) expect(await region(name).findByText(content)).toBeTruthy();
      }
      for (const [name, url, content] of SECTIONS) {
        if (url !== held) continue;
        expect(region(name).getByText('Loading')).toBeTruthy();
        expect(region(name).queryByText(content)).toBeNull();
      }
    }
  );

  it('fails one section at a time', async () => {
    serve({ broken: '/analytics/category-breakdown' });
    render(<DashboardPage />, { wrapper });
    expect(await region('Spend by category').findByRole('button', { name: /retry/i })).toBeTruthy();
    expect(await region('Net worth').findByText('Total net worth')).toBeTruthy();
    expect(await region('Budgets').findByText('Food')).toBeTruthy();
  });

  it('never asks for the combined summary, and asks for each section once', async () => {
    serve();
    render(<DashboardPage />, { wrapper });
    await region('Recent activity').findByText('Corner shop');
    expect(requested).not.toContain('/dashboard');
    for (const url of new Set(SECTIONS.map((s) => s[1])))
      expect(requested.filter((u) => u === url)).toHaveLength(1);
  });
});

describe('a write marks only what it changed as stale (#54)', () => {
  const WATCHED = {
    netWorth: keys.analytics.netWorthTotal(null),
    spend: keys.analytics.categorySpend(null),
    recent: keys.transactions.list({ limit: 10 }),
    budgets: keys.budgets.list(),
    accounts: keys.accounts.all,
    people: keys.people.all,
    categories: keys.categories.all,
    banks: keys.bankProviders,
  };

  /** Runs one write against a full cache and names the entries it marked stale. */
  async function staleAfter(
    write: () => { mutateAsync: (v: never) => Promise<unknown> },
    v: unknown
  ) {
    for (const key of Object.values(WATCHED)) client.setQueryData(key, []);
    vi.spyOn(apiClient, 'delete').mockResolvedValue({ data: null });
    vi.spyOn(apiClient, 'post').mockResolvedValue({ data: { id: 'x', name: 'Robin' } });
    const { result } = renderHook(write, { wrapper });
    await result.current.mutateAsync(v as never);
    const stale = () =>
      Object.entries(WATCHED)
        .filter(([, key]) => client.getQueryState(key)?.isInvalidated)
        .map(([name]) => name);
    await waitFor(() => expect(stale().length).toBeGreaterThan(0));
    return stale();
  }

  it('transaction: every figure it moves, but not categories or bank links', async () => {
    expect(await staleAfter(useDeleteTransaction, { id: 't1', title: 'Corner shop' })).toEqual([
      'netWorth',
      'spend',
      'recent',
      'budgets',
      'accounts',
      'people',
    ]);
  });

  it('account: debts too, since a debt is in its account\u2019s currency (#347)', async () => {
    const account = { ...DATA['/accounts'][0], notes: null } as unknown as Account;
    vi.spyOn(apiClient, 'put').mockResolvedValue({ data: { ...account, currency: 'GBP' } });
    const edited = {
      name: 'Everyday',
      account_type: 'CHECKING',
      currency: 'GBP',
      notes: '',
    };
    expect(await staleAfter(() => useSaveAccount(account), edited)).toContain('people');
  });

  it('budget: budgets only', async () => {
    expect(await staleAfter(useDeleteBudget, budget)).toEqual(['budgets']);
  });

  it('new person: people only', async () => {
    expect(
      await staleAfter(() => useSavePerson(undefined), {
        name: 'Robin',
        email: '',
        phone: '',
        notes: '',
      })
    ).toEqual(['people']);
  });
});
