/**
 * A failed candidate lookup is "unknown", not "nothing to link" (#159).
 *
 * The convert dialog used to read an errored lookup as an empty one, so Convert stayed
 * enabled next to the error and made a second copy of a transaction that was already on the
 * other account. These tests mount the real dialog and fake only the HTTP client.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import React from 'react';
import { apiClient } from '@/api/client';
import type { Transaction } from '@/api/types';

vi.mock('@/lib/preferences', () => ({
  usePreferences: () => ({
    prefs: { default_currency: 'EUR' },
    fmt: { date: (d: string) => d, money: (n: number) => String(n) },
  }),
}));

const { ConvertDialog } = await import('@/features/transactions/components/dialogs/ConvertDialog');

const accounts = [
  { id: 'cur', name: 'Current', account_type: 'CHECKING', currency: 'EUR', is_active: true },
  { id: 'sav', name: 'Savings', account_type: 'SAVINGS', currency: 'EUR', is_active: true },
];
const tx = {
  id: 't1',
  account_id: 'cur',
  title: 'Move to savings',
  amount: '-250.00',
  date: '2026-09-25T10:00:00Z',
} as Transaction;
const match = { ...tx, id: 't2', account_id: 'sav', title: 'From current', amount: '250.00' };

const found = (rows: unknown[]) => ({
  data: rows,
  headers: { 'x-total-count': String(rows.length) },
});

/** What the next candidate lookup answers. */
let lookup: () => Promise<unknown>;
let client: QueryClient;
let post: ReturnType<typeof vi.spyOn>;

beforeEach(() => {
  // jsdom has neither; the account picker's list needs both.
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    }
  );
  Element.prototype.scrollIntoView = () => {};
  vi.spyOn(apiClient, 'get').mockImplementation(((url: string) =>
    url === '/transactions'
      ? lookup()
      : Promise.resolve({ data: url === '/accounts' ? accounts : [], headers: {} })) as never);
  post = vi.spyOn(apiClient, 'post').mockResolvedValue({ data: {} } as never);
});

afterEach(() => {
  cleanup();
  client.clear();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

async function openAndPickSavings() {
  client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <ConvertDialog open onOpenChange={() => {}} tx={tx} />
    </QueryClientProvider>
  );
  await waitFor(() => expect(client.getQueryCache().findAll({ type: 'active' })).not.toEqual([]));
  fireEvent.click(screen.getByRole('combobox'));
  fireEvent.click(await screen.findByRole('option', { name: /^Savings/ }));
}

const button = (name: string) => screen.getByRole('button', { name }) as HTMLButtonElement;

describe('convert dialog when the candidate lookup fails (#159)', () => {
  it.each([
    ['a server error', () => Promise.reject(new Error('Lookup failed')), /Lookup failed/],
    [
      'a missing match count',
      () => Promise.resolve({ data: [match], headers: {} }),
      /did not report how many transactions/,
    ],
  ])('keeps Convert disabled after %s', async (_name, respond, message) => {
    lookup = respond;
    await openAndPickSavings();

    await screen.findByText(message);
    expect(button('Convert').disabled).toBe(true);
    expect(screen.queryByText(/A new one will be created/)).toBeNull();
    fireEvent.click(button('Convert'));
    expect(post).not.toHaveBeenCalled();
  });

  it('converts once the user chooses to create a new transaction', async () => {
    lookup = () => Promise.reject(new Error('Lookup failed'));
    await openAndPickSavings();
    await screen.findByText('Lookup failed');

    fireEvent.click(button('Create a new transaction instead'));
    expect(button('Convert').disabled).toBe(false);
    fireEvent.click(button('Convert'));

    await waitFor(() =>
      expect(post).toHaveBeenCalledWith('/transactions/t1/convert-to-transfer', {
        account_id: 'sav',
      })
    );
  });

  it('offers the match, not a new transaction, when a retry succeeds', async () => {
    lookup = () => Promise.reject(new Error('Lookup failed'));
    await openAndPickSavings();
    await screen.findByText('Lookup failed');

    lookup = () => Promise.resolve(found([match]));
    await act(() => client.refetchQueries({ queryKey: ['convert-candidates'] }));

    const radio = await screen.findByRole('radio');
    expect(button('Convert').disabled).toBe(true);
    fireEvent.click(radio);
    fireEvent.click(button('Link transactions'));

    await waitFor(() =>
      expect(post).toHaveBeenCalledWith('/transactions/t1/convert-to-transfer', {
        account_id: 'sav',
        counterpart_transaction_id: 't2',
      })
    );
  });

  it('still offers Convert when the lookup succeeds and finds nothing', async () => {
    lookup = () => Promise.resolve(found([]));
    await openAndPickSavings();

    await screen.findByText(/A new one will be created/);
    expect(button('Convert').disabled).toBe(false);
  });
});
