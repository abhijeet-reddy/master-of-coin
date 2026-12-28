/**
 * Every person in a split carries a sync tag on the transaction details (#69).
 *
 * The tag has to be there in every state, and has to be true: a trashed transaction's
 * records are `deleted` and used to show nothing at all, and a failed lookup used to be
 * reported as "Not synced".
 */

import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, render, screen } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import React from 'react';
import { apiClient } from '@/api/client';
import { keys } from '@/api/keys';
import type { SplitSyncStatus, SyncStatusType } from '@/api/types';
import { SplitSyncBadge } from '@/features/transactions/components/SplitSyncBadge';
import { invalidateAfterWrite } from '@/features/transactions/hooks/useTxMutations';

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const record = (sync_status: SyncStatusType): SplitSyncStatus => ({
  id: 'r1',
  transaction_split_id: 's1',
  split_provider_id: 'p1',
  provider_type: 'splitwise' as SplitSyncStatus['provider_type'],
  external_expense_id: '42',
  sync_status,
  retry_count: 0,
  external_url: 'https://www.splitwise.com/expenses/42',
});

function mount() {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={qc}>
      <SplitSyncBadge splitId="s1" />
    </QueryClientProvider>
  );
  return qc;
}

const answer = (records: SplitSyncStatus[]) =>
  vi.spyOn(apiClient, 'get').mockResolvedValue({ data: records });

describe('split sync tag (#69)', () => {
  it.each<[string, SplitSyncStatus[], string]>([
    ['never pushed', [], 'Not synced'],
    ['synced', [record('synced')], 'Synced'],
    ['pending', [record('pending')], 'Syncing...'],
    ['failed', [record('failed')], 'Failed'],
    ['removed from the provider', [record('deleted')], 'Not synced'],
  ])('%s', async (_name, records, text) => {
    answer(records);
    mount();
    expect(await screen.findByText(text)).toBeTruthy();
  });

  it('does not call a person unsynced when the lookup failed', async () => {
    vi.spyOn(apiClient, 'get').mockRejectedValue(new Error('offline'));
    mount();
    expect(await screen.findByText('Sync unknown')).toBeTruthy();
    expect(screen.queryByText('Not synced')).toBeNull();
  });

  it('refreshes after a transaction write instead of keeping the old tag', async () => {
    answer([record('synced')]);
    const qc = mount();
    await screen.findByText('Synced');
    answer([record('deleted')]);
    invalidateAfterWrite(qc);
    expect(await screen.findByText('Not synced')).toBeTruthy();
    expect(qc.getQueryState(keys.splitSyncStatus('s1'))?.isInvalidated).toBe(false);
  });
});
