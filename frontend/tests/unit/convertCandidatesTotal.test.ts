import { afterEach, describe, expect, it, vi } from 'vitest';
import { apiClient } from '@/api/client';
import { getConvertCandidates } from '@/api/transfers';
import type { Transaction } from '@/api/types';

/** `n` placeholder candidate rows; only the count matters here. */
const rows = (n: number) =>
  Array.from(
    { length: n },
    (_, i) =>
      ({ id: `t${i}`, title: `Row ${i}`, amount: '10.00', date: '2026-01-01' }) as Transaction
  );

function respond(data: Transaction[], headers: Record<string, string> = {}) {
  return vi.spyOn(apiClient, 'get').mockResolvedValue({
    data,
    headers,
    status: 200,
    statusText: 'OK',
    config: {},
  } as never);
}

const search = (q?: string) =>
  getConvertCandidates('ref', '-10.00', '2026-01-02T00:00:00Z', 'acc', q);

afterEach(() => vi.restoreAllMocks());

describe('convert candidate total (#135)', () => {
  it('takes the total from X-Total-Count, not the page length', async () => {
    respond(rows(20), { 'x-total-count': '137' });
    const res = await search('rent');
    expect(res.candidates).toHaveLength(20);
    expect(res.total).toBe(137);
  });

  it('accepts a true empty result with a count of 0', async () => {
    respond([], { 'x-total-count': '0' });
    await expect(search()).resolves.toEqual({ candidates: [], total: 0 });
  });

  it('rejects instead of guessing when the count header is missing', async () => {
    respond(rows(5));
    await expect(search()).rejects.toThrow(/how many transactions/);
  });

  it.each(['', '  ', 'abc', '-1', '12.5'])('rejects a malformed count header %j', async (value) => {
    respond(rows(5), { 'x-total-count': value });
    await expect(search()).rejects.toThrow(/how many transactions/);
  });
});
