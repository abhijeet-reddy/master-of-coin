import { afterEach, describe, expect, it, vi } from 'vitest';
import { apiClient } from '@/api/client';
import { getTransactions } from '@/api/transactions';
import type { Transaction } from '@/api/types';

/** A page of `n` placeholder rows; only the count matters here. */
const rows = (n: number) => Array.from({ length: n }, (_, i) => ({ id: `t${i}` }) as Transaction);

function respond(data: Transaction[], headers: Record<string, string> = {}) {
  return vi.spyOn(apiClient, 'get').mockResolvedValue({
    data,
    headers,
    status: 200,
    statusText: 'OK',
    config: {},
  } as never);
}

afterEach(() => vi.restoreAllMocks());

describe('getTransactions pagination (#88)', () => {
  it('takes the total from X-Total-Count, not the page length', async () => {
    respond(rows(100), { 'x-total-count': '1204' });
    const page = await getTransactions({ limit: 100, offset: 0 });
    expect(page.pagination.total).toBe(1204);
    expect(page.pagination.has_more).toBe(true);
  });

  it('offers no next page when the total is an exact multiple of the page size', async () => {
    respond(rows(100), { 'x-total-count': '200' });
    const last = await getTransactions({ limit: 100, offset: 100 });
    expect(last.pagination).toEqual({ total: 200, limit: 100, offset: 100, has_more: false });
  });

  it('reports a full single page as complete', async () => {
    respond(rows(50), { 'x-total-count': '50' });
    const page = await getTransactions({ limit: 50 });
    expect(page.pagination.has_more).toBe(false);
    expect(page.pagination.total).toBe(50);
  });

  it('rejects instead of guessing when the count header is missing', async () => {
    respond(rows(100));
    await expect(getTransactions({ limit: 100 })).rejects.toThrow(/how many transactions/);
  });

  it.each(['', 'abc', '-1', '12.5'])('rejects a malformed count header %j', async (value) => {
    respond(rows(10), { 'x-total-count': value });
    await expect(getTransactions({ limit: 100 })).rejects.toThrow(/how many transactions/);
  });
});
