// #183: a bank row that is already in the ledger is asked about, never imported or linked by itself.
import { act, renderHook } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import React from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { apiClient } from '@/api/client';
import type { BankMatchCandidate } from '@/api/types';
import type { BankImportRequest, BankSyncReport } from '@/api/types/bankProvider';
import { bankImportPreload } from '@/features/jobs/lib/bankImport';
import { useImport } from '@/features/transactions/hooks/useImport';
import {
  importLabel,
  linkedRows,
  MatchAction,
  type RowChoice,
} from '@/features/transactions/lib/importModel';

vi.mock('@/ui', () => ({ toast: { success: vi.fn(), error: vi.fn(), info: vi.fn() } }));

const originalAdapter = apiClient.defaults.adapter;
afterEach(() => {
  apiClient.defaults.adapter = originalAdapter;
});

const candidate = (transaction_id: string, days_apart = 0): BankMatchCandidate => ({
  transaction_id,
  title: 'By hand',
  date: '2026-12-10T10:00:00Z',
  amount: '-3.00',
  confidence: days_apart ? 'LOW' : 'MEDIUM',
  days_apart,
});

const report = {
  account_id: 'acc',
  bank_provider_id: 'bp',
  transactions: ['twin-1', 'twin-2', 'plain'].map((external_id) => ({
    external_id,
    date: '2026-12-10T00:00:00Z',
    amount: '-3',
    currency: 'EUR',
    description: `BANK ${external_id}`,
    merchant_name: null,
    already_imported: false,
  })),
} as unknown as BankSyncReport;

const matches = [
  { external_id: 'twin-1', candidates: [candidate('tx-1'), candidate('tx-2', 3)] },
  { external_id: 'twin-2', candidates: [candidate('tx-1')] },
];

const LINK: RowChoice = { action: MatchAction.Link, transactionId: 'tx-1' };
const NEW: RowChoice = { action: MatchAction.New };
const SKIP: RowChoice = { action: MatchAction.Skip };

/** The review as the bank report opens it, recording what it submits. */
function review() {
  const sent: BankImportRequest[] = [];
  apiClient.defaults.adapter = async (config) => {
    if (config.method === 'post') {
      expect(config.url).toBe('/bank-providers/sync/sync-1/imports');
      sent.push(JSON.parse(config.data as string) as BankImportRequest);
    }
    const data = { job_id: 'job-1', status: 'COMPLETED', total_items: 1 };
    return { data, status: 200, statusText: 'OK', headers: {}, config };
  };
  const client = new QueryClient();
  const wrapper = ({ children }: { children: React.ReactNode }) =>
    React.createElement(QueryClientProvider, { client }, children);
  const { result } = renderHook(
    () => useImport('', bankImportPreload('sync-1', report, matches)!),
    {
      wrapper,
    }
  );
  return {
    result,
    choose: (id: string, c: RowChoice) => act(() => result.current.choose(id, c)),
    submit: async () => {
      await act(async () => {
        await result.current.commit.mutateAsync();
      });
      return sent[0];
    },
  };
}

describe('bank rows with a match (#183)', () => {
  it('leaves undecided rows out of the import', async () => {
    const r = review();
    expect([...r.result.current.state.selected]).toEqual(['plain']);
    const req = await r.submit();
    expect(req.transactions.map((t) => t.title)).toEqual(['BANK plain']);
    expect(req.transactions.map((t) => t.external_transaction_id)).toEqual(['plain']);
    expect(req.links).toEqual([]);
  });

  it('links one twin and imports the other, each with its own bank id', async () => {
    const r = review();
    r.choose('twin-1', LINK);
    r.choose('twin-2', NEW);
    const req = await r.submit();
    expect(req.links).toEqual([{ external_transaction_id: 'twin-1', transaction_id: 'tx-1' }]);
    expect(req.transactions.map((t) => [t.external_transaction_id, t.title])).toEqual([
      ['twin-2', 'BANK twin-2'],
      ['plain', 'BANK plain'],
    ]);
  });

  it('uses the last choice made', () => {
    const r = review();
    r.choose('twin-1', NEW);
    expect(r.result.current.state.selected.has('twin-1')).toBe(true);
    r.choose('twin-1', LINK);
    expect(r.result.current.state.selected.has('twin-1')).toBe(false);
    r.choose('twin-1', SKIP);
    expect(linkedRows(r.result.current.state.rows, r.result.current.state.choices).size).toBe(0);
  });

  it('never decides a matched row through "select all"', () => {
    const r = review();
    r.choose('twin-2', NEW);
    act(() => r.result.current.toggleAll(true));
    expect([...r.result.current.state.selected]).toEqual(['twin-2', 'plain']);
    act(() => r.result.current.toggleAll(false));
    expect([...r.result.current.state.selected]).toEqual(['twin-2']);
  });

  it('does not count or categorise a linked row', () => {
    const r = review();
    r.choose('twin-1', LINK);
    act(() => r.result.current.editSelected({ category_id: 'food' }));
    expect(r.result.current.summary).toMatchObject({ total: 1, expenses: 3 });
    expect(r.result.current.rows.map((x) => x.category_id)).toEqual([undefined, undefined, 'food']);
  });

  it('knows which row took an existing transaction', () => {
    const r = review();
    r.choose('twin-2', LINK);
    const { rows, choices } = r.result.current.state;
    expect(linkedRows(rows, choices).get('tx-1')).toBe(2);
  });
});

describe('importLabel', () => {
  it('says what will be created and what will only be linked', () => {
    expect(importLabel(1, 0)).toBe('Import 1 row');
    expect(importLabel(4, 0)).toBe('Import 4 rows');
    expect(importLabel(0, 1)).toBe('Link 1 row');
    expect(importLabel(3, 2)).toBe('Import 3, link 2');
  });
});
