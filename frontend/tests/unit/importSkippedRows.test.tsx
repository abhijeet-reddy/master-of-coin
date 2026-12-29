/**
 * The import result names the row the user saw, not its place in the request (#189), and counts
 * the skipped rows in the headline and the toast (#215).
 *
 * Only the kept rows are sent, so the server's index shifts as soon as one is unticked, linked
 * or skipped. These tests mount the real dialog and fake only the HTTP client.
 */

import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import React from 'react';
import { apiClient } from '@/api/client';
import type { ParsedTransaction } from '@/api/types';
import { toast, TooltipProvider } from '@/ui';

vi.mock('@/lib/preferences', () => ({
  usePreferences: () => ({
    prefs: { default_currency: 'EUR' },
    fmt: { date: (d: string) => d, money: (n: number) => String(n) },
  }),
}));

const { ImportDialog } = await import('@/features/transactions/components/dialogs/ImportDialog');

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
  rows: [
    row('a', 'Bakery'),
    row('b', 'Tesco', { matches: [match] }),
    row('c', 'Cinema'),
    row('d', 'Netflix'),
  ],
  metadata: { bank_provider_id: 'bp', external_transaction_ids: ['a', 'b', 'c', 'd'] },
};

let client: QueryClient;
let post: ReturnType<typeof vi.spyOn>;
/** How many of the last rows sent the server skips. */
let skips: number;
/** Extra fields of the server's answer. */
let answer: Record<string, unknown>;

beforeEach(() => {
  skips = 1;
  answer = {};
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
  vi.spyOn(apiClient, 'get').mockResolvedValue({ data: [], headers: {} } as never);
  post = vi.spyOn(apiClient, 'post').mockImplementation(((_: string, body: unknown) => {
    const sent = (body as { transactions: unknown[] }).transactions.length;
    return Promise.resolve({
      data: {
        success: true,
        data: {
          created: sent - skips,
          transfers: 0,
          failed: 0,
          transactions: [],
          linked: 0,
          // The server leaves `errors` out when it skipped nothing.
          ...(skips
            ? {
                errors: Array.from({ length: skips }, (_, i) => ({
                  index: sent - skips + i,
                  error: 'Already imported, skipped.',
                })),
              }
            : {}),
          ...answer,
        },
      },
    });
  }) as never);
  client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <TooltipProvider>
        <ImportDialog open onOpenChange={() => {}} accountId="cur" preload={preload} />
      </TooltipProvider>
    </QueryClientProvider>
  );
});

afterEach(() => {
  cleanup();
  client.clear();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it('names the skipped row by its review number and title when earlier rows were left out', async () => {
  fireEvent.click(screen.getByRole('checkbox', { name: 'Import row 1' }));
  fireEvent.click(screen.getByRole('button', { name: 'Import 2 rows' }));

  await screen.findByText('Row 4, Netflix: Already imported, skipped.');
  await waitFor(() => expect(post).toHaveBeenCalledTimes(1));
});

it('uses the title as the user edited it', async () => {
  fireEvent.change(screen.getByLabelText('Title, row 3'), { target: { value: 'Date night' } });
  fireEvent.click(screen.getByRole('checkbox', { name: 'Import row 4' }));
  fireEvent.click(screen.getByRole('button', { name: 'Import 2 rows' }));

  await screen.findByText('Row 3, Date night: Already imported, skipped.');
});

/** Imports the three rows that start ticked; returns the headline and the toast text. */
async function importAll() {
  const success = vi.spyOn(toast, 'success').mockImplementation((() => '') as never);
  fireEvent.click(screen.getByRole('button', { name: 'Import 3 rows' }));
  const headline = await screen.findByText(/transactions? imported/);
  await waitFor(() => expect(success).toHaveBeenCalledTimes(1));
  return { headline, toast: success.mock.calls[0]?.[1]?.description };
}

it('counts one skipped row in the headline and the toast, and warns (#215)', async () => {
  const done = await importAll();
  expect(done.headline.textContent).toBe('2 transactions imported, 1 skipped.');
  expect(done.toast).toBe('2 imported, 1 skipped, 0 failed.');
  expect(done.headline.closest('p')?.className).toMatch(/warn/);
});

it('counts every skipped row when none was imported (#215)', async () => {
  skips = 3;
  const done = await importAll();
  expect(done.headline.textContent).toBe('0 transactions imported, 3 skipped.');
  expect(done.toast).toBe('0 imported, 3 skipped, 0 failed.');
});

it('counts skipped rows next to linked and refused ones (#215)', async () => {
  answer = { linked: 1, link_errors: [{ external_transaction_id: 'b', error: 'Taken.' }] };
  const done = await importAll();
  expect(done.headline.textContent).toBe(
    '2 transactions imported, 1 linked to transactions you already had, 1 not linked, 1 skipped.'
  );
  expect(done.toast).toBe('2 imported, 1 linked, 1 skipped, 1 failed.');
});

it('does not mention skipped rows when there are none (#215)', async () => {
  skips = 0;
  const done = await importAll();
  expect(done.headline.textContent).toBe('3 transactions imported.');
  expect(done.toast).toBe('3 imported, 0 failed.');
  expect(done.headline.closest('p')?.className).toMatch(/info/);
});
