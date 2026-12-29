/**
 * Figures from an account in another currency carry THAT account's symbol (#204): the other
 * leg of a transfer, and each account's line in a portfolio sync report. Before, both printed
 * the primary currency's symbol, and the two legs were compared as if they were one currency.
 */

import { afterEach, beforeAll, describe, expect, it, vi } from 'vitest';
import { cleanup, render, screen, waitFor, within } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import React, { type ReactNode } from 'react';
import { MemoryRouter } from 'react-router-dom';
import { apiClient } from '@/api/client';
import { keys } from '@/api/keys';
import { AccountType, type Account, type PortfolioSyncReport, type Transaction } from '@/api/types';
import { PortfolioReportPanel } from '@/features/jobs/components/SyncReports';
import { TxDetail } from '@/features/transactions/components/TxDetail';
import { otherLeg, type LedgerContext } from '@/features/transactions/lib/ledger';
import { TooltipProvider } from '@/ui';

beforeAll(() => {
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    }
  );
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const acct = (id: string, currency: string, archived = false): Account => ({
  id,
  name: `Acct ${id}`,
  account_type: AccountType.CHECKING,
  currency: currency as Account['currency'],
  balance: 0,
  is_active: true,
  archived_at: archived ? '2026-09-01T00:00:00Z' : null,
});

const ACCOUNTS = [
  acct('eur', 'EUR'),
  acct('eur2', 'EUR'),
  acct('gbp', 'GBP'),
  acct('old', 'GBP', true),
];
const ACTIVE = ACCOUNTS.filter((a) => !a.archived_at);

/** Answers the accounts list and the rates; `accounts` can fail or never answer. */
function serve(accounts: () => Promise<unknown> = () => Promise.resolve({ data: ACCOUNTS })) {
  vi.spyOn(apiClient, 'get').mockImplementation((url: string) =>
    url === '/accounts'
      ? accounts()
      : Promise.resolve({ data: { result: 'success', conversion_rates: { EUR: 1, GBP: 0.8 } } })
  );
}

function mount(ui: ReactNode, cached?: Account[]) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  if (cached) client.setQueryData(keys.accounts.all, cached);
  return render(
    <QueryClientProvider client={client}>
      <TooltipProvider>
        <MemoryRouter>{ui}</MemoryRouter>
      </TooltipProvider>
    </QueryClientProvider>
  );
}

const ctx: LedgerContext = {
  base: 'EUR',
  rates: { base: 'EUR', rates: { EUR: 1, GBP: 0.8 } },
  accounts: new Map(ACTIVE.map((a) => [a.id, a])),
  categories: new Map(),
};

const transfer = (from: string, amount: string, to: string, linked: string): Transaction => ({
  id: 't1',
  user_id: 'u',
  account_id: from,
  title: 'Move',
  amount,
  date: '2026-09-25T10:00:00Z',
  created_at: '',
  updated_at: '',
  transfer_info: {
    transfer_id: 'tr1',
    linked_account_id: to,
    linked_account_name: `Acct ${to}`,
    linked_amount: linked,
  },
});

const detail = (tx: Transaction, cached: Account[] | undefined = ACTIVE) =>
  mount(<TxDetail tx={tx} ctx={ctx} />, cached);

/** The "Other leg" value cell, without the screen-reader equivalent. */
async function legText() {
  const cell = (await screen.findByText('Other leg')).nextElementSibling as HTMLElement;
  const copy = cell.cloneNode(true) as HTMLElement;
  copy.querySelectorAll('.sr-only').forEach((n) => n.remove());
  return copy.textContent;
}

describe('otherLeg', () => {
  const leg = (amount: string, currency?: string) => ({ amount, currency });

  it('has nothing to add when both legs are the same money', () => {
    expect(otherLeg(leg('-100', 'EUR'), leg('100', 'EUR'))).toBeNull();
  });
  it('compares amounts only within one currency', () => {
    expect(otherLeg(leg('-100', 'GBP'), leg('95', 'GBP'))).toEqual({ delta: 5 });
    expect(otherLeg(leg('-100', 'EUR'), leg('85', 'GBP'))).toEqual({ delta: null });
  });
  it('still shows the leg when equal numbers are different money', () => {
    expect(otherLeg(leg('-100', 'EUR'), leg('100', 'GBP'))).toEqual({ delta: null });
  });
  it('makes no comparison when a currency is unknown', () => {
    expect(otherLeg(leg('-100', 'EUR'), leg('95'))).toEqual({ delta: null });
    expect(otherLeg(leg('-100'), leg('95'))).toEqual({ delta: null });
  });
});

describe('transfer detail, other leg', () => {
  it('shows the pounds that arrived as pounds, and claims no loss', async () => {
    serve();
    detail(transfer('eur', '-100.00', 'gbp', '85.00'));
    expect(await legText()).toBe('+£85.00');
    expect(screen.queryByText(/arrived/)).toBeNull();
  });

  it('shows the euros that were sent as euros on the pound side', async () => {
    serve();
    detail(transfer('gbp', '85.00', 'eur', '-100.00'));
    expect(await legText()).toBe('-€100.00');
    expect(screen.queryByText(/arrived/)).toBeNull();
  });

  it('finds the currency of an archived account', async () => {
    serve();
    detail(transfer('eur', '-100.00', 'old', '85.00'));
    expect(await legText()).toBe('+£85.00');
  });

  it('keeps the comparison for two legs in one currency', async () => {
    serve();
    detail(transfer('eur', '-100.00', 'eur2', '95.00'));
    expect(await legText()).toBe('+€95.00Less arrived');
  });

  it.each([
    ['less, sending side', '-100.00', '95.00', '+€95.00Less arrived'],
    ['less, receiving side', '95.00', '-100.00', '-€100.00Less arrived'],
    ['more, sending side', '-100.00', '105.00', '+€105.00More arrived'],
    ['more, receiving side', '105.00', '-100.00', '-€100.00More arrived'],
  ])('says what arrived whichever leg is open (#224): %s', async (_, own, linked, want) => {
    serve();
    detail(transfer('eur', own, 'eur2', linked));
    expect(await legText()).toBe(want);
  });

  it('stays out of the way when the legs match', async () => {
    serve();
    detail(transfer('eur', '-100.00', 'eur2', '100.00'));
    await waitFor(() => expect(apiClient.get).toHaveBeenCalled());
    await screen.findByText('Sent to');
    expect(screen.queryByText('Other leg')).toBeNull();
  });

  it('uses the active accounts already loaded when the lookup fails', async () => {
    serve(() => Promise.reject(new Error('down')));
    detail(transfer('eur', '-100.00', 'gbp', '85.00'));
    expect(await legText()).toBe('+£85.00');
  });

  it('shows a bare number, never the primary symbol, when the currency cannot be found', async () => {
    serve(() => Promise.reject(new Error('down')));
    detail(transfer('eur', '-100.00', 'old', '85.00'));
    expect(await legText()).toBe('+85.00');
  });
});

describe('portfolio sync report', () => {
  const line = (id: string) => ({
    account_id: id,
    account_name: `Acct ${id}`,
    provider_type: 'TRADING_212',
    previous_balance: '1000.00',
    new_value: '1050.00',
    adjustment_amount: '50.00',
    status: 'synced',
  });
  const report = {
    synced_accounts: [line('gbp'), line('eur'), line('old')],
    total_synced: 3,
    total_failed: 0,
  } as PortfolioSyncReport;

  const figures = (id: string) => {
    const row = screen.getByRole('link', { name: `Acct ${id}` }).closest('tr') as HTMLElement;
    return within(row)
      .getAllByRole('cell')
      .slice(1, 4)
      .map((c) => {
        const copy = c.cloneNode(true) as HTMLElement;
        copy.querySelectorAll('.sr-only').forEach((n) => n.remove());
        return copy.textContent;
      });
  };

  it('prints every figure in its own account currency', async () => {
    serve();
    mount(<PortfolioReportPanel report={report} />);
    await waitFor(() => expect(figures('gbp')).toEqual(['£1,000.00', '£1,050.00', '+£50.00']));
    expect(figures('eur')).toEqual(['€1,000.00', '€1,050.00', '+€50.00']);
    expect(figures('old')).toEqual(['£1,000.00', '£1,050.00', '+£50.00']);
  });

  it('shows no figure until the currencies are known', () => {
    serve(() => new Promise(() => {}));
    mount(<PortfolioReportPanel report={report} />);
    expect(figures('gbp')).toEqual(['', '', '']);
  });

  it('drops the symbol when the accounts cannot be loaded', async () => {
    serve(() => Promise.reject(new Error('down')));
    mount(<PortfolioReportPanel report={report} />);
    await waitFor(() => expect(figures('gbp')).toEqual(['1,000.00', '1,050.00', '+50.00']));
  });
});
