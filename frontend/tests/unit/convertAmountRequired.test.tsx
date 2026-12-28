/**
 * Converting to a transfer needs an amount when the two legs can differ (#190).
 *
 * The dialog used to say a blank amount would use the current rate. Nothing looks a rate up,
 * so the server refused it. These tests mount the real dialog and fake only the HTTP client.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import React from 'react';
import { apiClient } from '@/api/client';
import type { Transaction } from '@/api/types';
import { TooltipProvider } from '@/ui';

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
  { id: 'gbp', name: 'Pounds', account_type: 'CHECKING', currency: 'GBP', is_active: true },
];
const tx = {
  id: 't1',
  account_id: 'cur',
  title: 'Move money',
  amount: '-250.00',
  date: '2026-09-25T10:00:00Z',
} as Transaction;
const match = { ...tx, id: 't2', account_id: 'gbp', title: 'From current', amount: '213.40' };

let candidates: unknown[];
let client: QueryClient;
let post: ReturnType<typeof vi.spyOn>;

beforeEach(() => {
  candidates = [];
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
    Promise.resolve(
      url === '/transactions'
        ? { data: candidates, headers: { 'x-total-count': String(candidates.length) } }
        : { data: url === '/accounts' ? accounts : [], headers: {} }
    )) as never);
  post = vi.spyOn(apiClient, 'post').mockResolvedValue({ data: {} } as never);
});

afterEach(() => {
  cleanup();
  client.clear();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

async function openAndPick(account: RegExp) {
  client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <TooltipProvider>
        <ConvertDialog open onOpenChange={() => {}} tx={tx} />
      </TooltipProvider>
    </QueryClientProvider>
  );
  await waitFor(() => expect(client.getQueryCache().findAll({ type: 'active' })).not.toEqual([]));
  fireEvent.click(screen.getByRole('combobox'));
  fireEvent.click(await screen.findByRole('option', { name: account }));
}

const button = (name: string) => screen.getByRole('button', { name }) as HTMLButtonElement;
const type = (label: RegExp, value: string) =>
  fireEvent.change(screen.getByLabelText(label), { target: { value } });
const sent = (body: object) =>
  waitFor(() => expect(post).toHaveBeenCalledWith('/transactions/t1/convert-to-transfer', body));

describe('convert dialog amount (#190)', () => {
  it('asks for the amount when the currencies differ and never offers a blank', async () => {
    await openAndPick(/^Pounds/);

    await screen.findByText(/different currencies\. Enter the amount on Pounds\.$/);
    expect(screen.queryByText(/leave it blank|current rate/)).toBeNull();
    for (const blank of ['', '0', '-5']) {
      type(/Amount on Pounds/, blank);
      expect(button('Convert').disabled).toBe(true);
    }
    fireEvent.click(button('Convert'));
    expect(post).not.toHaveBeenCalled();

    type(/Amount on Pounds/, '213.40');
    expect(button('Convert').disabled).toBe(false);
    fireEvent.click(button('Convert'));
    await sent({ account_id: 'gbp', counterpart_amount: 213.4 });
  });

  it('links an existing transaction in another currency without an amount', async () => {
    candidates = [match];
    await openAndPick(/^Pounds/);

    fireEvent.click(await screen.findByRole('radio'));
    fireEvent.click(button('Link transactions'));
    await sent({ account_id: 'gbp', counterpart_transaction_id: 't2' });
  });

  it('asks for the amount once "different amount" is switched on, and not before', async () => {
    await openAndPick(/^Savings/);

    await screen.findByText(/A new one will be created/);
    expect(button('Convert').disabled).toBe(false);
    fireEvent.click(screen.getByRole('switch'));
    expect(button('Convert').disabled).toBe(true);

    type(/Amount on Savings/, '249');
    fireEvent.click(button('Convert'));
    await sent({ account_id: 'sav', counterpart_amount: 249 });
  });
});
