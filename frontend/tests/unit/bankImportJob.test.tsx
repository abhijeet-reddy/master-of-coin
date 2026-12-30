/**
 * A bank import runs in the background (#57): the review follows it, it goes on when the dialog
 * is closed, and its end is told once on whatever page the user is.
 *
 * These tests mount the real dialog and watcher and fake only the HTTP client.
 */
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import React, { useState } from 'react';
import { MemoryRouter } from 'react-router-dom';
import { apiClient } from '@/api/client';
import { keys } from '@/api/keys';
import type { ParsedTransaction } from '@/api/types';
import type { BankImportItem } from '@/api/types/bankProvider';
import { toast, TooltipProvider } from '@/ui';

vi.mock('@/lib/preferences', () => ({
  usePreferences: () => ({
    prefs: { default_currency: 'EUR' },
    fmt: { date: (d: string) => d, money: (n: number) => String(n) },
  }),
}));

const { ImportDialog } = await import('@/features/transactions/components/dialogs/ImportDialog');
const { BankImportWatcher } = await import('@/app/BankImportWatcher');

const match = {
  transaction_id: 't1',
  title: 'Weekly shop',
  date: '2026-12-01',
  amount: '-20.00',
} as unknown as NonNullable<ParsedTransaction['matches']>[number];

const row = (id: string, title: string, p: Partial<ParsedTransaction> = {}): ParsedTransaction => ({
  temp_id: id,
  title,
  amount: '-20.00',
  date: '2026-12-01',
  is_valid: true,
  is_potential_duplicate: false,
  ...p,
});

// Row 2 may already be in the ledger; left without a choice it is not sent.
const preload = {
  accountId: 'cur',
  syncJobId: 'sync-1',
  rows: [
    row('a', 'Bakery'),
    row('b', 'Tesco', { matches: [match] }),
    row('c', 'Cinema'),
    row('d', 'Netflix'),
  ],
};

const item = (id: string, status: BankImportItem['status'], error?: string): BankImportItem => ({
  external_transaction_id: id,
  status,
  title: id,
  error,
});

const report = (total: number, items: BankImportItem[]) => {
  const count = (s: BankImportItem['status']) => items.filter((i) => i.status === s).length;
  return {
    items,
    summary: {
      total,
      processed: items.length,
      created: count('created'),
      transfers: 0,
      linked: count('linked'),
      skipped: count('skipped'),
      failed: count('failed'),
    },
  };
};

/** What the server says about each job now. */
let jobs: Record<string, Record<string, unknown>>;
let client: QueryClient;
let post: ReturnType<typeof vi.spyOn>;
const told = { success: vi.fn(), error: vi.fn() };

function App() {
  const [open, setOpen] = useState(true);
  return (
    <>
      <ImportDialog open={open} onOpenChange={setOpen} preload={preload} />
      <BankImportWatcher />
    </>
  );
}

beforeEach(() => {
  jobs = { 'job-1': { status: 'PENDING', result: null } };
  // jsdom has neither; the category picker needs both.
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    }
  );
  Element.prototype.scrollIntoView = () => {};
  vi.spyOn(apiClient, 'get').mockImplementation(((url: string) => {
    const id = /^\/jobs\/(.+)$/.exec(url)?.[1];
    return Promise.resolve({ data: id ? { id, ...jobs[id] } : [], headers: {} });
  }) as never);
  post = vi.spyOn(apiClient, 'post').mockImplementation(((url: string) => {
    const job_id = url.endsWith('/retry') ? 'job-2' : 'job-1';
    return Promise.resolve({ data: { job_id, status: 'PENDING', total_items: 3 } });
  }) as never);
  told.success = vi.spyOn(toast, 'success').mockImplementation((() => 0) as never) as never;
  told.error = vi.spyOn(toast, 'error').mockImplementation((() => 0) as never) as never;
  client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <MemoryRouter>
      <QueryClientProvider client={client}>
        <TooltipProvider>
          <App />
        </TooltipProvider>
      </QueryClientProvider>
    </MemoryRouter>
  );
});

afterEach(() => {
  cleanup();
  client.clear();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

const start = () => fireEvent.click(screen.getByRole('button', { name: 'Import 3 rows' }));
const LONG = { timeout: 3000 };

it('shows how far the import is, then what it did', async () => {
  start();
  await screen.findByText('Waiting to start');
  const bar = screen.getByRole('progressbar', { name: 'Import progress' });
  expect(bar.getAttribute('aria-valuenow')).toBeNull();

  jobs['job-1'] = { status: 'RUNNING', result: report(3, [item('a', 'created')]) };
  await screen.findByText('1 of 3 rows', {}, LONG);
  expect(bar.getAttribute('aria-valuenow')).toBe('1');
  expect(told.success).not.toHaveBeenCalled();

  const all = [item('a', 'created'), item('c', 'created'), item('d', 'created')];
  jobs['job-1'] = { status: 'COMPLETED', result: report(3, all) };
  await screen.findByText('3 transactions imported.', {}, LONG);
  screen.getByText(/Everything went through/);
  await waitFor(() => expect(told.success).toHaveBeenCalledTimes(1));
  expect(told.success.mock.calls[0]).toEqual(['Import complete', { description: '3 imported.' }]);
});

it('goes on after the dialog is closed and then refreshes the ledger', async () => {
  const refresh = vi.spyOn(client, 'invalidateQueries');
  start();
  await screen.findByText('Waiting to start');
  const dialog = screen.getByRole('dialog');
  fireEvent.click(within(dialog).getAllByRole('button', { name: 'Close' })[0]);
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
  expect(refresh).not.toHaveBeenCalled();

  const mixed = [item('a', 'created'), item('c', 'skipped'), item('d', 'failed', 'No.')];
  jobs['job-1'] = { status: 'COMPLETED', result: report(3, mixed) };
  await waitFor(() => expect(told.error).toHaveBeenCalledTimes(1), LONG);
  expect(told.error.mock.calls[0]).toMatchObject([
    'Some rows were not imported',
    { description: '1 imported, 1 skipped, 1 failed.', action: { label: 'Open job' } },
  ]);
  const refreshed = refresh.mock.calls.map(([f]) => f?.queryKey);
  expect(refreshed).toContainEqual(keys.transactions.all);
  expect(refreshed).toContainEqual(keys.accounts.all);
  expect(refreshed).toContainEqual(keys.jobs.all);
});

it('names failed and skipped rows by their review number and edited title (#189, #215)', async () => {
  fireEvent.change(screen.getByLabelText('Title, row 3'), { target: { value: 'Date night' } });
  start();
  const mixed = [item('a', 'created'), item('d', 'skipped'), item('c', 'failed', 'No category.')];
  jobs['job-1'] = { status: 'COMPLETED', result: report(3, mixed) };
  const headline = await screen.findByText(/transaction imported/, {}, LONG);
  expect(headline.textContent).toBe('1 transaction imported, 1 skipped, 1 failed.');
  expect(headline.closest('p')?.className).toMatch(/warn/);
  screen.getByText('Row 3, Date night: No category.');
  screen.getByText('Row 4, Netflix: Already imported, skipped.');
});

it('says where a stopped import got to and imports the rest', async () => {
  start();
  const error = 'Interrupted by worker restart. Please retry.';
  jobs['job-1'] = { status: 'FAILED', error, result: report(3, [item('a', 'created')]) };
  const alert = await screen.findByText(/The import stopped after 1 of 3 rows/, {}, LONG);
  expect(alert.textContent).toContain(error);
  await waitFor(() => expect(told.error).toHaveBeenCalledTimes(1));
  expect(told.error.mock.calls[0]).toMatchObject([
    'Import stopped',
    { description: `1 imported. ${error}` },
  ]);

  jobs['job-2'] = {
    status: 'COMPLETED',
    result: report(2, [item('c', 'created'), item('d', 'created')]),
  };
  fireEvent.click(screen.getByRole('button', { name: 'Try again' }));
  await screen.findByText('2 transactions imported.', {}, LONG);
  expect(post).toHaveBeenLastCalledWith(
    '/bank-providers/imports/job-1/retry',
    undefined,
    expect.anything()
  );
  await waitFor(() => expect(told.success).toHaveBeenCalledTimes(1));
});

it('keeps the review open when the server refuses the rows', async () => {
  post.mockRejectedValue(new Error('Title is too long.'));
  start();
  await screen.findByText('Title is too long.');
  screen.getByRole('button', { name: 'Import 3 rows' });
});
