/**
 * The default account per currency (#42): picked in Settings > Preferences, and the
 * account a new transaction starts on.
 */
import { QueryClient, QueryClientProvider, useQuery } from '@tanstack/react-query';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { ReactNode } from 'react';
import { MemoryRouter } from 'react-router-dom';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { apiClient } from '@/api/client';
import { keys } from '@/api/keys';
import { getPreferences } from '@/api/preferences';
import { AccountType, type Account } from '@/api/types';
import { PreferencesTab } from '@/features/settings/components/PreferencesTab';
import { byCurrency } from '@/features/settings/lib/defaultAccounts';
import { TransactionFormDialog } from '@/features/transactions/components/dialogs/TransactionFormDialog';
import { TxFormMode } from '@/features/transactions/forms/transactionForm';
import { PreferencesProvider } from '@/lib/preferences';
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
const JOINT = acct('eur2', 'Joint', 'EUR');
const POUNDS = acct('gbp', 'Pounds', 'GBP');
const DEBT = acct('debt', 'Debt with Sam', 'USD', AccountType.DEBT);

let accounts: Account[];
let defaults: Record<string, string>;
let currency: string;
let gate: Promise<void> | null;

const stored = () => ({
  default_currency: currency,
  date_format: 'DD/MM/YYYY',
  number_locale: 'en-US',
  week_start: 1,
  default_accounts: defaults,
});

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
  Element.prototype.hasPointerCapture = () => false;
});

beforeEach(() => {
  accounts = [EVERYDAY, JOINT, POUNDS, DEBT];
  defaults = {};
  currency = 'EUR';
  gate = null;
  vi.spyOn(apiClient, 'get').mockImplementation((async (url: string) => {
    if (url === '/accounts') await gate;
    const data = url === '/accounts' ? accounts : url === '/preferences' ? stored() : [];
    return { data, headers: {} };
  }) as never);
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

/** Feeds the preferences to the page from the query cache, as the app root does. */
function Bridge({ children }: { children: ReactNode }) {
  const { data } = useQuery({
    queryKey: keys.preferences,
    queryFn: getPreferences,
    staleTime: Infinity,
  });
  return data ? <PreferencesProvider prefs={data}>{children}</PreferencesProvider> : null;
}

function mount(node: ReactNode) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <MemoryRouter>
      <QueryClientProvider client={client}>
        <TooltipProvider>
          <Bridge>{node}</Bridge>
        </TooltipProvider>
      </QueryClientProvider>
    </MemoryRouter>
  );
  return client;
}

const picker = (name: string) => screen.findByRole('combobox', { name });

async function pick(name: string, option: RegExp) {
  fireEvent.click(await picker(name));
  fireEvent.click(await screen.findByRole('option', { name: option }));
}

describe('the account a new transaction starts on', () => {
  const open = (defaultAccountId?: string) =>
    mount(
      <TransactionFormDialog
        open
        onOpenChange={() => {}}
        source={{ mode: TxFormMode.Create, defaultAccountId }}
      />
    );
  const account = () => screen.findByRole('combobox', { name: 'Account' });

  it('is the default account of the default currency', async () => {
    defaults = { EUR: 'eur2', GBP: 'gbp' };
    open();
    await waitFor(async () => expect((await account()).textContent).toBe('Joint'));
  });

  it('follows the default currency', async () => {
    defaults = { EUR: 'eur2', GBP: 'gbp' };
    currency = 'GBP';
    open();
    await waitFor(async () => expect((await account()).textContent).toBe('Pounds'));
  });

  it('stays empty when the default currency has no default account', async () => {
    defaults = { GBP: 'gbp' };
    const client = open();
    await waitFor(() => expect(client.getQueryData(keys.accounts.all)).toBeTruthy());
    expect((await account()).textContent).toBe('Pick an account');
  });

  it('is the account whose page the form was opened from', async () => {
    defaults = { EUR: 'eur2' };
    open('gbp');
    await waitFor(async () => expect((await account()).textContent).toBe('Pounds'));
  });

  it('is not a default the picker does not offer', async () => {
    defaults = { EUR: 'archived' };
    const client = open();
    await waitFor(() => expect(client.getQueryData(keys.accounts.all)).toBeTruthy());
    expect((await account()).textContent).toBe('Pick an account');
  });

  it('never replaces an account picked while the list was reloading', async () => {
    defaults = { EUR: 'eur2' };
    const client = open();
    await waitFor(async () => expect((await account()).textContent).toBe('Joint'));
    await pick('Account', /^Pounds/);
    await act(() => client.invalidateQueries({ queryKey: keys.accounts.all }));
    expect((await account()).textContent).toBe('Pounds');
  });
});

describe('Settings > Preferences > Default accounts', () => {
  const put = () =>
    vi.spyOn(apiClient, 'put').mockImplementation((async (_url: string, body: object) => {
      if ('default_accounts' in body) defaults = body.default_accounts as Record<string, string>;
      return { data: { ...stored(), ...body } };
    }) as never);
  const save = () => screen.getByRole('button', { name: 'Save default accounts' });

  it('lists currencies with the default one first, names A to Z', () => {
    const groups = byCurrency([POUNDS, JOINT, acct('a', 'Aussie', 'AUD'), EVERYDAY], 'GBP');
    expect(groups.map((g) => [g.currency, g.accounts.map((a) => a.name)])).toEqual([
      ['GBP', ['Pounds']],
      ['AUD', ['Aussie']],
      ['EUR', ['Everyday', 'Joint']],
    ]);
  });

  it('offers a picker per currency, without debt accounts, and saves only the accounts', async () => {
    defaults = { EUR: 'eur' };
    const sent = put();
    mount(<PreferencesTab />);
    expect((await picker('EUR account')).textContent).toBe('Everyday');
    expect((await picker('GBP account')).textContent).toBe('None');
    expect(screen.queryByRole('combobox', { name: 'USD account' })).toBeNull();
    expect((save() as HTMLButtonElement).disabled).toBe(true);

    await pick('GBP account', /^Pounds/);
    fireEvent.click(save());
    await waitFor(() =>
      expect(sent).toHaveBeenCalledWith('/preferences', {
        default_accounts: { EUR: 'eur', GBP: 'gbp' },
      })
    );
    await waitFor(() => expect((save() as HTMLButtonElement).disabled).toBe(true));
    expect((await picker('GBP account')).textContent).toBe('Pounds');
  });

  it('clears a default with None', async () => {
    defaults = { EUR: 'eur' };
    const sent = put();
    mount(<PreferencesTab />);
    await pick('EUR account', /^None$/);
    fireEvent.click(save());
    await waitFor(() =>
      expect(sent).toHaveBeenCalledWith('/preferences', { default_accounts: {} })
    );
  });

  it('keeps unsaved display changes when the accounts are saved', async () => {
    put();
    mount(<PreferencesTab />);
    const display = await screen.findByRole('combobox', { name: 'Default currency' });
    fireEvent.keyDown(display, { key: 'Enter' });
    fireEvent.keyDown(await screen.findByRole('option', { name: 'GBP' }), { key: 'Enter' });
    await waitFor(() => expect(display.textContent).toBe('GBP'));

    await pick('EUR account', /^Joint/);
    fireEvent.click(save());
    await waitFor(() => expect((save() as HTMLButtonElement).disabled).toBe(true));
    expect(display.textContent).toBe('GBP');
  });

  it('shows why a save was refused and keeps the pick', async () => {
    vi.spyOn(apiClient, 'put').mockRejectedValue({
      isAxiosError: true,
      response: { status: 422, data: { error: 'The default account for EUR is archived' } },
    });
    mount(<PreferencesTab />);
    await pick('EUR account', /^Joint/);
    fireEvent.click(save());
    const panel = screen.getByRole('region', { name: 'Default accounts' });
    expect((await within(panel).findByRole('alert')).textContent).toContain('is archived');
    expect((await picker('EUR account')).textContent).toBe('Joint');
  });

  it('points to Accounts when there is nothing to pick', async () => {
    accounts = [DEBT];
    mount(<PreferencesTab />);
    expect(await screen.findByRole('link', { name: 'Go to accounts' })).toBeTruthy();
  });
});
