/**
 * A copy of a transaction never goes into an account the form does not show (#254).
 * The copy used to carry the source's `account_id` even when the account picker had no
 * option for it, so the field read "Pick an account" while saving still worked.
 */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { apiClient } from '@/api/client';
import { keys } from '@/api/keys';
import { AccountType, type Account, type Transaction } from '@/api/types';
import { TransactionFormDialog } from '@/features/transactions/components/dialogs/TransactionFormDialog';
import { TxFormMode } from '@/features/transactions/forms/transactionForm';
import { TooltipProvider } from '@/ui';

const acct = (
  id: string,
  name: string,
  currency: string,
  type = AccountType.CHECKING
): Account => ({
  id,
  name,
  account_type: type,
  currency: currency as Account['currency'],
  balance: 0,
  is_active: true,
  archived_at: null,
});
const EVERYDAY = acct('eur', 'Everyday', 'EUR');
const POUNDS = acct('gbp', 'Pounds', 'GBP');
const DEBT = acct('debt', 'Debt with Sam', 'EUR', AccountType.DEBT);

const tx = (account_id: string): Transaction => ({
  id: 't1',
  user_id: 'u',
  account_id,
  title: 'Pub',
  amount: '-20.00',
  date: '2026-08-01T12:00:00Z',
  created_at: '',
  updated_at: '',
});

const PICK = 'Pick the account it was paid from';
let listed: Account[];
let gate: Promise<void> | null;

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

beforeEach(() => {
  listed = [EVERYDAY, POUNDS, DEBT];
  gate = null;
  vi.spyOn(apiClient, 'get').mockImplementation((async (url: string) => {
    if (url === '/accounts') await gate;
    return { data: url === '/accounts' ? listed : [], headers: {} };
  }) as never);
  vi.spyOn(apiClient, 'post').mockResolvedValue({ data: tx('eur') } as never);
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function openCopy(source: Transaction, cached?: Account[]) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  if (cached) client.setQueryData(keys.accounts.all, cached);
  render(
    <QueryClientProvider client={client}>
      <TooltipProvider>
        <TransactionFormDialog
          open
          onOpenChange={() => {}}
          source={{ mode: TxFormMode.Duplicate, tx: source }}
        />
      </TooltipProvider>
    </QueryClientProvider>
  );
  return client;
}
const accountField = () => screen.getByRole('combobox', { name: /^Account/ });
const amountBox = () => screen.getByLabelText(/^Amount/).parentElement!;
const addCopy = () => fireEvent.click(screen.getByRole('button', { name: 'Add copy' }));
async function pick(name: RegExp) {
  fireEvent.click(accountField());
  fireEvent.click(await screen.findByRole('option', { name }));
}
const accountsLoaded = (client: QueryClient) =>
  waitFor(() => expect(client.getQueryState(keys.accounts.all)?.status).toBe('success'));

describe('duplicating a transaction whose account the picker does not offer (#254)', () => {
  it.each([
    ['an archived account', 'archived'],
    ['a debt account', 'debt'],
  ])('asks for an account instead of saving into %s', async (_, id) => {
    const client = openCopy(tx(id));
    await accountsLoaded(client);
    addCopy();
    expect(await screen.findByText(PICK)).toBeTruthy();
    expect(apiClient.post).not.toHaveBeenCalled();

    await pick(/^Pounds/);
    expect(amountBox().textContent).toContain('GBP');
    addCopy();
    await waitFor(() => expect(apiClient.post).toHaveBeenCalledTimes(1));
    expect(vi.mocked(apiClient.post).mock.calls[0][1]).toMatchObject({
      account_id: 'gbp',
      amount: -20,
      title: 'Pub',
    });
  });

  it('drops an account that was archived since the list was cached', async () => {
    listed = [EVERYDAY];
    openCopy(tx('gbp'), [EVERYDAY, POUNDS]);
    expect(accountField().textContent).toBe('Pounds');
    await waitFor(() => expect(accountField().textContent).toBe('Pick an account'));
    addCopy();
    expect(await screen.findByText(PICK)).toBeTruthy();
    expect(apiClient.post).not.toHaveBeenCalled();
  });
});

describe('duplicating a transaction of an account in use', () => {
  it('keeps the account and saves into it', async () => {
    openCopy(tx('gbp'));
    await waitFor(() => expect(accountField().textContent).toBe('Pounds'));
    expect(amountBox().textContent).toContain('GBP');
    addCopy();
    await waitFor(() => expect(apiClient.post).toHaveBeenCalledTimes(1));
    expect(vi.mocked(apiClient.post).mock.calls[0][1]).toMatchObject({ account_id: 'gbp' });
  });

  it('fills it in and clears the message when accounts load after a save attempt', async () => {
    let release = () => {};
    gate = new Promise((r) => (release = r));
    openCopy(tx('gbp'));
    addCopy();
    expect(await screen.findByText(PICK)).toBeTruthy();
    expect(apiClient.post).not.toHaveBeenCalled();
    await act(async () => release());
    await waitFor(() => expect(accountField().textContent).toBe('Pounds'));
    expect(screen.queryByText(PICK)).toBeNull();
  });

  it('leaves a different picked account alone when the list changes', async () => {
    const client = openCopy(tx('gbp'));
    await waitFor(() => expect(accountField().textContent).toBe('Pounds'));
    await pick(/^Everyday/);
    listed = [EVERYDAY];
    await act(() => client.refetchQueries({ queryKey: keys.accounts.all }));
    expect(accountField().textContent).toBe('Everyday');
  });
});
