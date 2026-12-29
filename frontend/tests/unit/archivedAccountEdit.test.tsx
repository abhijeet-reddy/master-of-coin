/**
 * Editing a transaction of an archived account keeps that account and its currency, and the
 * account filter names it (#242). Both looked the account up in the default `GET /accounts`,
 * which leaves archived accounts out. New transactions must still not offer it.
 */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { ReactNode } from 'react';
import { MemoryRouter } from 'react-router-dom';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { apiClient } from '@/api/client';
import { AccountType, type Account, type Transaction } from '@/api/types';
import { TransactionFormDialog } from '@/features/transactions/components/dialogs/TransactionFormDialog';
import { TxFormMode } from '@/features/transactions/forms/transactionForm';
import { TransactionsPage } from '@/features/transactions/pages/TransactionsPage';
import { TooltipProvider } from '@/ui';

const acct = (id: string, name: string, currency: string, archived = false): Account => ({
  id,
  name,
  account_type: AccountType.CHECKING,
  currency: currency as Account['currency'],
  balance: 0,
  is_active: !archived,
  archived_at: archived ? '2026-09-01T00:00:00Z' : null,
});
const ACCOUNTS = [
  acct('eur', 'Everyday', 'EUR'),
  acct('old', 'Old pounds', 'GBP', true),
  acct('older', 'Older rupees', 'INR', true),
];

const PUB: Transaction = {
  id: 't1',
  user_id: 'u',
  account_id: 'old',
  title: 'Pub',
  amount: '-20.00',
  date: '2026-08-01T12:00:00Z',
  created_at: '',
  updated_at: '',
};

beforeAll(() => {
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    }
  );
  Element.prototype.scrollIntoView = () => {};
});

/** Answers as the server does: archived accounts only when asked for. */
beforeEach(() => {
  vi.spyOn(apiClient, 'get').mockImplementation((async (
    url: string,
    config?: { params?: Record<string, unknown> }
  ) => {
    let data: unknown = [];
    if (url === '/accounts')
      data = config?.params?.include_archived ? ACCOUNTS : ACCOUNTS.filter((a) => !a.archived_at);
    if (url.startsWith('/exchange-rates'))
      data = { result: 'success', conversion_rates: { EUR: 1, GBP: 0.8, INR: 100 } };
    return { data, headers: { 'x-total-count': '0' } };
  }) as never);
  vi.spyOn(apiClient, 'put').mockResolvedValue({ data: PUB } as never);
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function wrap(ui: ReactNode, path = '/') {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={client}>
      <TooltipProvider>
        <MemoryRouter initialEntries={[path]}>{ui}</MemoryRouter>
      </TooltipProvider>
    </QueryClientProvider>
  );
}

const openForm = (mode: TxFormMode, tx?: Transaction) =>
  wrap(<TransactionFormDialog open onOpenChange={() => {}} source={{ mode, tx }} />);
const accountField = () => screen.getByRole('combobox', { name: /^Account/ });
const amountBox = () => screen.getByLabelText(/^Amount/).parentElement!;

async function offered() {
  fireEvent.click(accountField());
  await screen.findByRole('option', { name: /^Everyday/ });
  return screen.getAllByRole('option').map((o) => o.textContent);
}

describe('transactions of an archived account (#242)', () => {
  it('edit form shows the account and labels the amount in its currency', async () => {
    openForm(TxFormMode.Edit, PUB);
    await waitFor(() => expect(accountField().textContent).toBe('Old pounds'));
    expect(amountBox().textContent).toContain('GBP');
    expect(amountBox().textContent).not.toContain('EUR');
    // Its own account can be picked again; other archived accounts cannot.
    expect(await offered()).toEqual(['EverydayEUR', 'Old poundsGBP']);
  });

  it('saving the edit leaves the transaction in the archived account', async () => {
    openForm(TxFormMode.Edit, PUB);
    await waitFor(() => expect(accountField().textContent).toBe('Old pounds'));
    fireEvent.change(screen.getByLabelText(/^Title/), { target: { value: 'Pub lunch' } });
    fireEvent.click(screen.getByRole('button', { name: 'Save changes' }));
    await waitFor(() => expect(apiClient.put).toHaveBeenCalledTimes(1));
    expect(vi.mocked(apiClient.put).mock.calls[0]).toMatchObject([
      '/transactions/t1',
      { account_id: 'old', amount: -20, title: 'Pub lunch' },
    ]);
  });

  it.each([
    ['a new transaction', TxFormMode.Create, undefined],
    ['a copy', TxFormMode.Duplicate, PUB],
  ])('%s is not offered archived accounts', async (_, mode, tx) => {
    openForm(mode, tx);
    expect(await offered()).toEqual(['EverydayEUR']);
  });

  it('account filter names the archived account in the chip and the field', async () => {
    wrap(<TransactionsPage />, '/transactions?account=old');
    const chips = await screen.findByRole('group', { name: 'Active filters' });
    await waitFor(() => expect(chips.textContent).toContain('Account: Old pounds'));
    expect(within(chips).getByRole('button', { name: /Remove Account: Old pounds/ })).toBeTruthy();
    expect(accountField().textContent).toBe('Old pounds');
  });
});
