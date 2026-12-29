/**
 * The trash says which expenses a split provider still has, and why (#262).
 *
 * The delete answers 200 even when the provider refused, so the row is the only place that
 * can tell. It must not claim more than MOC knows: a create that got no answer may or may
 * not have left an expense behind.
 */

import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { MemoryRouter } from 'react-router-dom';
import { apiClient } from '@/api/client';
import { SplitProviderType, type SplitSyncStatus, type Transaction } from '@/api/types';
import { TrashPage } from '@/features/trash/pages/TrashPage';
import { Toaster, TooltipProvider } from '@/ui';

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const REASON = 'Deleting the expense on the provider failed: HTTP 503';

const expense = (over: Partial<SplitSyncStatus> = {}): SplitSyncStatus => ({
  id: 'r1',
  transaction_split_id: 's1',
  split_provider_id: 'p1',
  provider_type: SplitProviderType.SPLITWISE,
  external_expense_id: '42',
  sync_status: 'failed',
  last_error: REASON,
  retry_count: 1,
  external_url: 'https://www.splitwise.com/expenses/42',
  ...over,
});

const tx = (id: string, title: string, remaining_expenses?: SplitSyncStatus[]): Transaction => ({
  id,
  user_id: 'u1',
  account_id: 'a1',
  title,
  amount: '-18.40',
  date: '2026-12-20T12:00:00Z',
  created_at: '2026-12-20T12:00:00Z',
  updated_at: '2026-12-20T12:00:00Z',
  deleted_at: '2026-12-21T12:00:00Z',
  remaining_expenses,
});

let trash: Transaction[] = [];

function mount(rows: Transaction[]) {
  trash = rows;
  vi.spyOn(apiClient, 'get').mockImplementation(((url: string) =>
    Promise.resolve({
      data: url === '/transactions' ? trash : [],
      headers: { 'x-total-count': String(trash.length) },
    })) as typeof apiClient.get);
  render(
    <QueryClientProvider
      client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}
    >
      <TooltipProvider>
        <MemoryRouter>
          <TrashPage />
          <Toaster />
        </MemoryRouter>
      </TooltipProvider>
    </QueryClientProvider>
  );
}

const row = async (title: string) => within(await screen.findByRole('listitem', { name: title }));

describe('expenses still on the split provider (#262)', () => {
  it('names the provider and the reason on that row only', async () => {
    mount([tx('t1', 'Taxi', [expense()]), tx('t2', 'Lunch')]);

    const taxi = await row('Taxi');
    expect(taxi.getByText('Still on Splitwise')).toBeTruthy();
    expect(taxi.getByText(REASON)).toBeTruthy();
    expect(taxi.getByRole('link', { name: 'Open on Splitwise' }).getAttribute('href')).toBe(
      'https://www.splitwise.com/expenses/42'
    );
    const lunch = await row('Lunch');
    expect(lunch.queryByText(/still/i)).toBeNull();
  });

  it('does not claim an expense is there when that is not known', async () => {
    const unsure = expense({
      external_expense_id: null,
      external_url: null,
      last_error: 'The provider has one that may be it: "Taxi", 18.40 EUR.',
    });
    mount([tx('t1', 'Taxi', [unsure])]);

    const taxi = await row('Taxi');
    expect(taxi.getByText('May still be on Splitwise')).toBeTruthy();
    expect(taxi.queryByText('Still on Splitwise')).toBeNull();
    expect(taxi.queryByRole('link')).toBeNull();
    expect(taxi.getByRole('button', { name: 'Check again: Taxi on Splitwise' })).toBeTruthy();
  });

  it('shows one line per expense', async () => {
    const other = expense({
      id: 'r2',
      provider_type: SplitProviderType.SPLITPRO,
      sync_status: 'pending',
      last_error: null,
    });
    mount([tx('t1', 'Taxi', [expense(), other])]);

    const taxi = await row('Taxi');
    expect(taxi.getByText('Still on Splitwise')).toBeTruthy();
    expect(taxi.getByText('Still on SplitPro')).toBeTruthy();
    expect(taxi.getByText('The delete has not finished yet.')).toBeTruthy();
  });

  it('retries the delete and drops the note once the expense is gone', async () => {
    const post = vi.spyOn(apiClient, 'post').mockImplementation(() => {
      trash = [tx('t1', 'Taxi')];
      return Promise.resolve({ data: expense({ sync_status: 'deleted', last_error: null }) });
    });
    mount([tx('t1', 'Taxi', [expense()])]);

    const taxi = await row('Taxi');
    fireEvent.click(taxi.getByRole('button', { name: 'Try again: Taxi on Splitwise' }));

    expect(await screen.findByText('No longer on Splitwise')).toBeTruthy();
    expect(post).toHaveBeenCalledWith('/splits/r1/retry-sync');
    await waitFor(() => expect(taxi.queryByText('Still on Splitwise')).toBeNull());
    expect(taxi.getByRole('button', { name: 'Restore' })).toBeTruthy();
  });

  it('keeps the note, with the newest reason, when the retry fails', async () => {
    vi.spyOn(apiClient, 'post').mockImplementation(() => {
      trash = [tx('t1', 'Taxi', [expense({ last_error: 'Signed out of Splitwise' })])];
      return Promise.reject(new Error('offline'));
    });
    mount([tx('t1', 'Taxi', [expense()])]);

    const taxi = await row('Taxi');
    fireEvent.click(taxi.getByRole('button', { name: /^Try again/ }));

    expect(await screen.findByText('Retry failed')).toBeTruthy();
    expect(await taxi.findByText('Signed out of Splitwise')).toBeTruthy();
    expect(taxi.getByText('Still on Splitwise')).toBeTruthy();
  });
});
