// #184: an import row can be one side of a transfer between the user's own accounts.
import { act, renderHook } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import React from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { apiClient } from '@/api/client';
import type { BulkCreateRequest, ParsedTransaction } from '@/api/types';
import { useImport } from '@/features/transactions/hooks/useImport';
import { takenCounterparts } from '@/features/transactions/lib/importModel';

vi.mock('@/ui', () => ({ toast: { success: vi.fn(), error: vi.fn(), info: vi.fn() } }));

const originalAdapter = apiClient.defaults.adapter;
afterEach(() => {
  apiClient.defaults.adapter = originalAdapter;
});

const row = (temp_id: string, amount: string, category_id?: string): ParsedTransaction => ({
  temp_id,
  title: temp_id,
  amount,
  date: '2026-12-10T00:00:00Z',
  is_valid: true,
  is_potential_duplicate: false,
  category_id,
});

const TRANSFER = 'cat-transfer';

function review() {
  const rows = [row('out', '-250.00'), row('in', '40.00', 'cat-own'), row('x', '-9.50')];
  const sent: BulkCreateRequest[] = [];
  apiClient.defaults.adapter = async (config) => {
    sent.push(JSON.parse(config.data as string) as BulkCreateRequest);
    const data = { success: true, data: { created: 3, failed: 0, transactions: [], linked: 0 } };
    return { data, status: 200, statusText: 'OK', headers: {}, config };
  };
  const client = new QueryClient();
  const wrapper = ({ children }: { children: React.ReactNode }) =>
    React.createElement(QueryClientProvider, { client }, children);
  const metadata = {
    bank_provider_id: 'bp',
    external_transaction_ids: rows.map((r) => `ext-${r.temp_id}`),
  };
  const { result } = renderHook(() => useImport('', { rows, accountId: 'acc', metadata }), {
    wrapper,
  });
  const mark = (id: string, on = true) => act(() => result.current.markTransfer(id, on, TRANSFER));
  const set = (id: string, patch: Parameters<typeof result.current.setCounterpart>[1]) =>
    act(() => result.current.setCounterpart(id, patch));
  const category = (id: string) => result.current.rows.find((r) => r.temp_id === id)?.category_id;
  const submit = async () => {
    await act(async () => {
      await result.current.commit.mutateAsync();
    });
    return sent[0];
  };
  return { result, mark, set, category, submit };
}

describe('marking an import row as a transfer (#184)', () => {
  it('sends the other side per row and leaves the other rows and the bank links alone', async () => {
    const r = review();
    r.mark('out');
    r.set('out', { accountId: 'savings', candidateId: 'tx-9' });
    r.mark('in');
    r.set('in', { accountId: 'pounds', cross: true, createNew: true, counterpartAmount: '34.20' });
    const body = await r.submit();
    expect(body.transactions.map((t) => t.transfer)).toEqual([
      { account_id: 'savings', counterpart_transaction_id: 'tx-9' },
      { account_id: 'pounds', counterpart_amount: 34.2 },
      undefined,
    ]);
    expect(body.bank_sync_metadata?.external_transaction_ids).toEqual([
      'ext-out',
      'ext-in',
      'ext-x',
    ]);
  });

  it('gives an uncategorised row the Transfer category and takes it back', () => {
    const r = review();
    r.mark('out');
    r.mark('in');
    expect([r.category('out'), r.category('in')]).toEqual([TRANSFER, 'cat-own']);
    r.mark('out', false);
    r.mark('in', false);
    expect([r.category('out'), r.category('in')]).toEqual([undefined, 'cat-own']);
  });

  it('keeps a category picked after marking', () => {
    const r = review();
    r.mark('out');
    act(() => r.result.current.edit('out', { category_id: 'cat-picked' }));
    r.mark('out', false);
    expect(r.category('out')).toBe('cat-picked');
  });

  it('leaves transfers out of money in and out', () => {
    const r = review();
    r.mark('out');
    r.mark('in');
    expect(r.result.current.summary).toMatchObject({ total: 3, income: 0, expenses: 9.5 });
  });

  it('is open until the other side is settled', () => {
    const r = review();
    const open = () => r.result.current.transfers.open;
    r.mark('out');
    expect(open()).toBe(1);
    r.set('out', { accountId: 'savings' });
    expect(open()).toBe(1);
    r.set('out', { nothingToLink: true });
    expect(open()).toBe(0);
    r.set('out', { different: true });
    expect(open()).toBe(1);
    r.set('out', { counterpartAmount: '249' });
    expect(open()).toBe(0);
    r.set('out', { cross: true, different: false, counterpartAmount: '' });
    expect(open()).toBe(1);
  });

  it('does not count an unticked row, and remembers its answers', () => {
    const r = review();
    r.mark('out');
    act(() => r.result.current.toggle('out', false));
    expect(r.result.current.transfers).toEqual({ total: 0, open: 0 });
    act(() => r.result.current.toggle('out', true));
    expect(r.result.current.transfers).toEqual({ total: 1, open: 1 });
  });

  it('drops the linked transaction when the amount or date changes, not when the title does', () => {
    const r = review();
    r.mark('out');
    r.set('out', { accountId: 'savings', candidateId: 'tx-9' });
    act(() => r.result.current.edit('out', { title: 'Rent pot' }));
    expect(r.result.current.transfers.open).toBe(0);
    act(() => r.result.current.edit('out', { amount: '250.00' }));
    expect(r.result.current.state.transfers.out).toMatchObject({
      accountId: 'savings',
      candidateId: null,
    });
    expect(r.result.current.transfers.open).toBe(1);
  });

  it('knows which row already uses a transaction', () => {
    const r = review();
    r.mark('in');
    r.set('in', { accountId: 'savings', candidateId: 'tx-9' });
    const { rows, state } = r.result.current;
    expect([...takenCounterparts(rows, state.selected, state.transfers)]).toEqual([['tx-9', 2]]);
    expect(takenCounterparts(rows, new Set(), state.transfers).size).toBe(0);
  });
});
