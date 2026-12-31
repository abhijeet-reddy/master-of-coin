// #367: people and shares, or a split group, on the rows of an import review.
import { act, renderHook } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import React from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { apiClient } from '@/api/client';
import type { ParsedTransaction } from '@/api/types';
import type { BankImportReport, BankImportRequest } from '@/api/types/bankProvider';
import { useImport } from '@/features/transactions/hooks/useImport';
import { importProblems } from '@/features/transactions/lib/importModel';
import {
  equalDraft,
  splitProblem,
  whoIn,
  type SplitDraft,
} from '@/features/transactions/lib/importSplits';

vi.mock('@/ui', () => ({ toast: { success: vi.fn(), error: vi.fn(), info: vi.fn() } }));

const originalAdapter = apiClient.defaults.adapter;
afterEach(() => {
  apiClient.defaults.adapter = originalAdapter;
});

const row = (temp_id: string, amount: string): ParsedTransaction => ({
  temp_id,
  title: temp_id,
  amount,
  date: '2026-12-10T00:00:00Z',
  is_valid: true,
  is_potential_duplicate: false,
});

function review(fail = false) {
  const rows = [row('dinner', '-30.00'), row('repaid', '40.00'), row('bus', '-9.50')];
  const sent: BankImportRequest[] = [];
  apiClient.defaults.adapter = async (config) => {
    if (config.method === 'post') sent.push(JSON.parse(config.data as string) as BankImportRequest);
    if (fail) throw new Error('dinner: refused');
    const job = { job_id: 'job-1', status: 'COMPLETED', total_items: 3 };
    const data = config.url === '/people' ? [] : job;
    return { data, status: 200, statusText: 'OK', headers: {}, config };
  };
  const client = new QueryClient();
  const wrapper = ({ children }: { children: React.ReactNode }) =>
    React.createElement(QueryClientProvider, { client }, children);
  const preload = { rows, accountId: 'acc', syncJobId: 'sync-1' };
  const { result } = renderHook(() => useImport('', preload), { wrapper });
  const run = (f: (imp: typeof result.current) => void) => act(() => f(result.current));
  const shares = (id: string) => result.current.state.splits[id]?.people.map((p) => p.amount);
  const submit = async () => {
    await act(async () => {
      await result.current.commit.mutateAsync().catch(() => undefined);
    });
    return sent[0];
  };
  return { result, run, shares, submit };
}

const TWO = { groupId: '', personIds: ['arya', 'bran'] };
const manual = (...amounts: string[]): SplitDraft => ({
  groupId: '',
  people: amounts.map((amount, i) => ({ person_id: `p${i}`, amount })),
  mode: 'manual',
});

describe('splitting import rows (#367)', () => {
  it('divides every ticked row by itself, and sends only the rows that are split', async () => {
    const r = review();
    r.run((imp) => imp.toggle('bus', false));
    r.run((imp) => imp.splitSelected(TWO));
    r.run((imp) => imp.toggle('bus', true));
    // Money out leaves a part for the user; money in all came from the others.
    expect(r.shares('dinner')).toEqual(['10.00', '10.00']);
    expect(r.shares('repaid')).toEqual(['20.00', '20.00']);
    expect(r.result.current.splits).toEqual({ rows: 2, shared: 20, repaid: 40, problems: [] });
    const body = await r.submit();
    expect(body.transactions.map((t) => t.splits?.map((s) => s.amount))).toEqual([
      [10, 10],
      [20, 20],
      undefined,
    ]);
    expect(body.transactions.every((t) => !('split_group_id' in t))).toBe(true);
  });

  it('sends the group a row was split with', async () => {
    const r = review();
    r.run((imp) => imp.splitSelected({ groupId: 'flat', personIds: ['arya', 'bran'] }));
    r.run((imp) => imp.setSplit('dinner', { groupId: '' }));
    const body = await r.submit();
    expect(body.transactions.map((t) => t.split_group_id)).toEqual([undefined, 'flat', 'flat']);
  });

  it('moves equal shares with the amount, and checks typed ones again', () => {
    const r = review();
    r.run((imp) => imp.splitSelected(TWO));
    r.run((imp) => imp.edit('dinner', { amount: '-60.00' }));
    expect(r.shares('dinner')).toEqual(['20.00', '20.00']);

    r.run((imp) => imp.setSplit('dinner', manual('25.00', '25.00')));
    r.run((imp) => imp.edit('dinner', { amount: '-40.00' }));
    expect(r.shares('dinner')).toEqual(['25.00', '25.00']);
    expect(r.result.current.splits.problems).toEqual([
      { n: 1, title: 'dinner', reason: 'Shares cannot add up to more than the amount' },
    ]);
  });

  it('is a transfer or a split, never both', () => {
    const r = review();
    r.run((imp) => imp.markSplit('dinner', true));
    r.run((imp) => imp.markTransfer('dinner', true));
    expect(r.result.current.state.splits.dinner).toBeUndefined();
    r.run((imp) => imp.splitSelected(TWO));
    expect(Object.keys(r.result.current.state.splits)).toEqual(['repaid', 'bus']);
    r.run((imp) => imp.markSplit('dinner', true));
    expect(r.result.current.state.transfers.dinner).toBeUndefined();
  });

  it('holds the import until somebody is picked, and lets go when the split is removed', () => {
    const r = review();
    r.run((imp) => imp.markSplit('dinner', true));
    expect(r.result.current.splits.problems).toHaveLength(1);
    r.run((imp) => imp.markSplit('dinner', false));
    expect(r.result.current.splits).toEqual({ rows: 0, shared: 0, repaid: 0, problems: [] });
  });

  it('keeps every split when the import is refused', async () => {
    const r = review(true);
    r.run((imp) => imp.splitSelected(TWO));
    await r.submit();
    expect(r.result.current.state.step).toBe('preview');
    expect(Object.keys(r.result.current.state.splits)).toEqual(['dinner', 'repaid', 'bus']);
  });
});

describe('the split of one row', () => {
  it('gives one person who paid back the whole amount', () => {
    const [arya] = equalDraft('40.00', { groupId: '', personIds: ['arya'] }).people;
    expect(arya.amount).toBe('40.00');
  });

  it('is refused for the reasons of the transaction form', () => {
    expect(splitProblem(manual('10.00', '20.00'), '-30.00')).toBeNull();
    expect(splitProblem(manual('10.00', '20.01'), '-30.00')).toMatch(/more than the amount/);
    expect(splitProblem(manual('0'), '-30.00')).toMatch(/^Person 1: /);
    expect(splitProblem(manual('1.005'), '-30.00')).toMatch(/^Person 1: /);
    const twice = manual('1', '2');
    twice.people[1].person_id = 'p0';
    expect(splitProblem(twice, '-30.00')).toMatch(/^Person 2: /);
  });

  it('names a few people and counts the rest', () => {
    expect(whoIn(['Arya', 'Bran'])).toBe('Arya and Bran');
    expect(whoIn(['Arya', 'Bran', 'Jon', 'Sansa'])).toBe('Arya, Bran and 2 others');
  });
});

it('lists an imported row whose split was not sent', () => {
  const report = {
    items: [
      {
        external_transaction_id: 'dinner',
        status: 'created',
        title: 'dinner',
        sync_error: 'Down.',
      },
      { external_transaction_id: 'bus', status: 'created', title: 'bus' },
    ],
  } as unknown as BankImportReport;
  const rows = [row('dinner', '-30.00'), row('bus', '-9.50')];
  expect(importProblems(report, rows)).toEqual([
    {
      id: 'dinner',
      name: 'Row 1, dinner',
      reason: 'Imported, but its split was not sent. Down.',
    },
  ]);
});
