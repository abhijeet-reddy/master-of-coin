/**
 * Deleting a category from its own page never asks GET /transactions for the deleted id, which
 * the server answers with 404 (#228). Every other transactions list still refreshes.
 */

import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, render, screen, waitFor, within } from '@testing-library/react';
import { QueryClient, QueryClientProvider, useQuery } from '@tanstack/react-query';
import { MemoryRouter, Route, Routes } from 'react-router-dom';
import { apiClient } from '@/api/client';
import { keys } from '@/api/keys';
import { getTransactions } from '@/api/transactions';
import type { QueryParams } from '@/api/types';
import { CategoryDetailPage } from '@/features/categories/pages/CategoryDetailPage';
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

const books = { id: 'c1', name: 'Books' };
const fuel = { id: 'c2', name: 'Fuel' };

let deleted = false;
let client: QueryClient;
/** The `category_id` of each GET /transactions, before and after the delete. */
let before: unknown[] = [];
let after: unknown[] = [];

/** A list that stays on screen through the delete, like another panel of the app. */
function OtherList({ params }: { params: QueryParams }) {
  useQuery({
    queryKey: keys.transactions.list(params),
    queryFn: () => getTransactions(params),
  });
  return null;
}

function open(others: QueryParams[] = []) {
  render(
    <QueryClientProvider client={client}>
      <TooltipProvider>
        {others.map((p) => (
          <OtherList key={JSON.stringify(p)} params={p} />
        ))}
        <MemoryRouter initialEntries={['/categories/c1']}>
          <Routes>
            <Route path="/categories" element={<h1>All categories</h1>} />
            <Route path="/categories/:id" element={<CategoryDetailPage />} />
          </Routes>
        </MemoryRouter>
      </TooltipProvider>
    </QueryClientProvider>
  );
}

async function deleteFromPage() {
  (await screen.findByRole('button', { name: 'Delete' })).click();
  const dialog = within(await screen.findByRole('dialog', { name: 'Delete Books?' }));
  dialog.getByRole('button', { name: 'Delete category' }).click();
  expect(await screen.findByRole('heading', { name: 'All categories' })).toBeTruthy();
}

beforeEach(() => {
  deleted = false;
  before = [];
  after = [];
  client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  vi.spyOn(apiClient, 'get').mockImplementation(((
    url: string,
    config?: { params?: QueryParams }
  ) => {
    if (url === '/transactions') (deleted ? after : before).push(config?.params?.category_id);
    const data = url === '/categories' ? (deleted ? [fuel] : [books, fuel]) : [];
    return Promise.resolve({ data, headers: { 'x-total-count': '0' } });
  }) as never);
  vi.spyOn(apiClient, 'delete').mockImplementation((() => {
    deleted = true;
    return Promise.resolve({ data: undefined });
  }) as never);
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe('deleting a category from its own page (#228)', () => {
  it('leaves for the list without asking for the deleted category', async () => {
    open();
    // The spend chart and the ledger.
    await waitFor(() => expect(before).toEqual(['c1', 'c1']));
    await deleteFromPage();
    expect(after).toEqual([]);
  });

  it('refreshes the lists that do not name it, and only those', async () => {
    open([{ limit: 5 }, { category_id: 'c2' }, { category_id: 'c2,c1' }]);
    await waitFor(() => expect(before).toHaveLength(5));
    await deleteFromPage();
    await waitFor(() => expect(after).toHaveLength(2));
    expect(new Set(after)).toEqual(new Set([undefined, 'c2']));
    // Still out of date, so the next screen that opens it reads it again.
    const mixed = keys.transactions.list({ category_id: 'c2,c1' });
    expect(client.getQueryState(mixed)?.isInvalidated).toBe(true);
  });
});
