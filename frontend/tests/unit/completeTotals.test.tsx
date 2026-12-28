import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { renderHook, waitFor } from '@testing-library/react';
import type { ReactNode } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { apiClient } from '@/api/client';
import { getAllTransactions } from '@/api/transactions';
import type { QueryParams, Transaction } from '@/api/types';
import { usePeriodSpend } from '@/features/budgets/hooks/useBudgetQueries';
import { useDebtContext } from '@/lib/useDebtContext';

vi.mock('@/lib/preferences', () => ({
  usePreferences: () => ({ prefs: { default_currency: 'EUR' } }),
}));

/** Figures summed from rows must cover every matching row, not the first 1000 (#160). */

const row = (i: number) =>
  ({
    id: `t${i}`,
    account_id: 'acc',
    amount: '-2.00',
    date: '2026-01-01T00:00:00Z',
    splits: [{ person_id: 'p1', amount: '1.00' }],
  }) as unknown as Transaction;
const rows = (n: number) => Array.from({ length: n }, (_, i) => row(i));

/** Serves `/transactions` in pages from `read(call)`, and refuses an oversized page as the server does. */
function serve(read: (call: number) => Transaction[]) {
  const calls: QueryParams[] = [];
  vi.spyOn(apiClient, 'get').mockImplementation((async (
    url: string,
    config?: { params: QueryParams }
  ) => {
    if (url === '/categories') return { data: [{ id: 'c1', name: 'Groceries' }], headers: {} };
    if (url !== '/transactions') return { data: [{ id: 'acc', currency: 'EUR' }], headers: {} };
    const params = config!.params;
    const limit = Number(params.limit);
    const offset = Number(params.offset);
    if (limit > 1000) throw new Error('422');
    const all = read(calls.push(params) - 1);
    return {
      data: all.slice(offset, offset + limit),
      headers: { 'x-total-count': String(all.length) },
    };
  }) as never);
  return calls;
}

function wrapper({ children }: { children: ReactNode }) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return <QueryClientProvider client={client}>{children}</QueryClientProvider>;
}

afterEach(() => vi.restoreAllMocks());

describe('getAllTransactions (#160)', () => {
  it.each([
    [0, 1],
    [1000, 1],
    [1001, 2],
    [2500, 3],
  ])('returns all %i rows in %i requests, in order', async (n, requests) => {
    const all = rows(n);
    const calls = serve(() => all);
    const got = await getAllTransactions({ sign: 'negative' });
    expect(got.map((t) => t.id)).toEqual(all.map((t) => t.id));
    expect(calls).toHaveLength(requests);
    expect(calls.every((c) => c.sign === 'negative')).toBe(true);
  });

  it('reads again when a row is removed between pages', async () => {
    const before = rows(1500);
    const after = before.slice(1);
    const calls = serve((call) => (call === 0 ? before : after));
    expect(await getAllTransactions()).toEqual(after);
    expect(calls).toHaveLength(4);
  });

  it('rejects instead of returning a partial set when the rows never settle', async () => {
    serve((call) => rows(1500 + call));
    await expect(getAllTransactions()).rejects.toThrow(/kept changing/);
  });

  it('rejects when a later page fails', async () => {
    serve((call) => {
      if (call === 1) throw new Error('page 2 failed');
      return rows(1500);
    });
    await expect(getAllTransactions()).rejects.toThrow('page 2 failed');
  });
});

describe('figures past 1000 rows (#160)', () => {
  it('debt balances count every split transaction', async () => {
    const calls = serve(() => rows(2300));
    const { result } = renderHook(() => useDebtContext(), { wrapper });
    await waitFor(() => expect(result.current.ready).toBe(true));
    expect(result.current.nets.get('p1')?.get('EUR')).toBe(2300);
    expect(calls.every((c) => c.has_splits === true)).toBe(true);
  });

  it('budget period spend holds every outgoing row in the window', async () => {
    const calls = serve(() => rows(1200));
    const { result } = renderHook(
      () => usePeriodSpend({ start: '2026-01-01', end: '2026-01-31' }, { category_id: 'c1' }),
      { wrapper }
    );
    await waitFor(() => expect(result.current.data).toBeDefined());
    expect(result.current.data).toHaveLength(1200);
    expect(calls[1]).toMatchObject({
      start_date: '2026-01-01T00:00:00Z',
      end_date: '2026-01-31T23:59:59Z',
      sign: 'negative',
      category_id: 'c1',
      offset: 1000,
    });
  });
});
