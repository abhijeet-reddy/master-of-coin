/**
 * A budget whose every category was deleted says so and offers to edit it, instead of asking
 * GET /transactions for an id the server answers with 404 (#206).
 */

import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, render, screen, waitFor, within } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { MemoryRouter, Route, Routes } from 'react-router-dom';
import { apiClient } from '@/api/client';
import { keys } from '@/api/keys';
import { BudgetHealth, type Budget, type BudgetFilters, type QueryParams } from '@/api/types';
import { BudgetDetailPage } from '@/features/budgets/pages/BudgetDetailPage';
import { BudgetsPage } from '@/features/budgets/pages/BudgetsPage';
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

const range = {
  id: 'r1',
  budget_id: 'b1',
  limit_amount: '100',
  period: 'MONTHLY',
  start_date: '2026-12-01',
  end_date: '2026-12-31',
};

const budgetOn = (filters: BudgetFilters): Budget => ({
  id: 'b1',
  name: 'Food',
  filters,
  active_range: range,
  current_spending: '0',
  percentage_used: 0,
  remaining: '100',
  status: BudgetHealth.OnTrack,
  days_left: 4,
  currency: 'EUR',
});

const groceries = { id: 'c1', name: 'Groceries' };
const NOTICE = /category was deleted, so nothing is counted/;

/** The category ids each GET /transactions asked for. */
let asked: unknown[] = [];

function serve(filters: BudgetFilters, categories: Array<{ id: string; name: string }>) {
  const budget = budgetOn(filters);
  const data: Record<string, unknown> = {
    '/budgets': [budget],
    '/budgets/b1': budget,
    '/budgets/b1/ranges': [range],
    '/categories': categories,
  };
  vi.spyOn(apiClient, 'get').mockImplementation(((
    url: string,
    config?: { params?: QueryParams }
  ) => {
    if (url === '/transactions') asked.push(config?.params?.category_id);
    return Promise.resolve({ data: data[url] ?? [], headers: { 'x-total-count': '0' } });
  }) as never);
}

let client: QueryClient;

function open(path: string) {
  render(
    <QueryClientProvider client={client}>
      <TooltipProvider>
        <MemoryRouter initialEntries={[path]}>
          <Routes>
            <Route path="/budgets" element={<BudgetsPage />} />
            <Route path="/budgets/:id" element={<BudgetDetailPage />} />
          </Routes>
        </MemoryRouter>
      </TooltipProvider>
    </QueryClientProvider>
  );
}

beforeEach(() => {
  asked = [];
  client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe('budget on a deleted category (#206)', () => {
  it.each([
    ['a list', { category_ids: ['gone'] }],
    ['the older single id', { category_id: 'gone' }],
  ])('says so and offers to edit, stored as %s', async (_, filters) => {
    serve(filters, [groceries]);
    open('/budgets/b1');
    expect(await screen.findByText(NOTICE)).toBeTruthy();
    const pace = within(screen.getByRole('region', { name: 'Pace this period' }));
    expect(screen.queryByRole('region', { name: 'Transactions this period' })).toBeNull();
    expect(asked).toEqual([]);

    pace.getByRole('button', { name: 'Edit budget' }).click();
    expect(await screen.findByRole('dialog', { name: 'Edit budget' })).toBeTruthy();
  });

  it('speaks of several when several were deleted', async () => {
    serve({ category_ids: ['gone', 'gone2'] }, [groceries]);
    open('/budgets/b1');
    expect(await screen.findByText(/categories were deleted, so nothing is counted/)).toBeTruthy();
    expect(asked).toEqual([]);
  });

  it('says so in the side panel of the budgets page', async () => {
    serve({ category_ids: ['gone'] }, [groceries]);
    open('/budgets');
    expect(await screen.findByText(NOTICE)).toBeTruthy();
    expect(asked).toEqual([]);
  });

  it('still asks for the categories that remain', async () => {
    serve({ category_ids: ['c1', 'gone'] }, [groceries]);
    open('/budgets/b1');
    expect(await screen.findByRole('region', { name: 'Transactions this period' })).toBeTruthy();
    await waitFor(() => expect(asked.length).toBeGreaterThan(0));
    expect(new Set(asked)).toEqual(new Set(['c1']));
    expect(screen.queryByText(NOTICE)).toBeNull();
  });

  it('reads the categories again before calling one deleted', async () => {
    // Cached before `c1` was added on another device.
    client.setQueryData(keys.categories.all, []);
    serve({ category_ids: ['c1'] }, [groceries]);
    open('/budgets/b1');
    expect(await screen.findByRole('region', { name: 'Transactions this period' })).toBeTruthy();
    expect(screen.queryByText(NOTICE)).toBeNull();
    await waitFor(() => expect(new Set(asked)).toEqual(new Set(['c1'])));
  });
});
