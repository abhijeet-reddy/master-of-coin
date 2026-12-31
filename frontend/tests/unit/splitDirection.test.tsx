/**
 * The Split section of a transaction's detail says who owes whom (#380). Every line read
 * "<name> owes you", also on a bill that person paid and on money they paid back.
 */

import { afterEach, beforeAll, describe, expect, it, vi } from 'vitest';
import { cleanup, render, screen, within } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import React from 'react';
import { MemoryRouter } from 'react-router-dom';
import { apiClient } from '@/api/client';
import type { Transaction, TransactionSplit } from '@/api/types';
import { TxDetail } from '@/features/transactions/components/TxDetail';
import type { LedgerContext } from '@/features/transactions/lib/ledger';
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

const ctx: LedgerContext = {
  base: 'EUR',
  rates: { base: 'EUR', rates: {} },
  accounts: new Map(),
  categories: new Map(),
};

const split = (name: string, amount: string) =>
  ({ id: `s-${name}`, person_id: name, person_name: name, amount }) as TransactionSplit;

const paidBy = (name: string, total_cost: string) =>
  ({
    payer_person_id: name,
    payer_person_name: name,
    currency: 'EUR',
    total_cost,
  }) as Transaction['debt_metadata'];

/** The section's lines as "label: amount", and the number of people it names. */
function lines(tx: Pick<Transaction, 'amount' | 'splits' | 'debt_metadata'>) {
  vi.spyOn(apiClient, 'get').mockResolvedValue({ data: [] });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <TooltipProvider>
        <MemoryRouter>
          <TxDetail
            tx={{
              id: 't1',
              user_id: 'u',
              account_id: 'a',
              title: 'Trip',
              date: '2026-09-25T10:00:00Z',
              created_at: '',
              updated_at: '',
              ...tx,
            }}
            ctx={ctx}
          />
        </MemoryRouter>
      </TooltipProvider>
    </QueryClientProvider>
  );
  const section = screen.getByRole('region', { name: 'Split' });
  const rows = [...section.querySelectorAll('dt')].map(
    (dt) => `${dt.textContent}: ${dt.nextElementSibling!.querySelector('data')!.textContent}`
  );
  return { rows, people: within(section).queryByText(/^\d+ (person|people)$/)?.textContent };
}

describe('split section', () => {
  it('says you owe the person who paid, with your own share', () => {
    expect(
      lines({
        amount: '-20000.00',
        splits: [split('Robin', '-20000.00')],
        debt_metadata: paidBy('Robin', '60000.00'),
      })
    ).toEqual({
      rows: ['Your share: €20,000.00', 'You owe Robin: €20,000.00'],
      people: undefined,
    });
  });

  it.each([
    ['part of', '-20.00', 'You owe Robin: €20.00'],
    ['all of', '0.00', 'You owe Robin: €0.00'],
    ['more than', '10.00', 'Robin owes you: €10.00'],
  ])('keeps your share apart from the debt when you paid %s it', (_, amount, line) => {
    expect(
      lines({
        amount: '-30.00',
        splits: [split('Robin', amount)],
        debt_metadata: paidBy('Robin', '93.00'),
      }).rows
    ).toEqual(['Your share: €30.00', line]);
  });

  it('says the payer owes you when they collected money for you', () => {
    expect(
      lines({
        amount: '50.00',
        splits: [split('Robin', '50.00')],
        debt_metadata: paidBy('Robin', '50.00'),
      }).rows
    ).toEqual(['Your share: €50.00', 'Robin owes you: €50.00']);
  });

  it('says money that came in was paid back', () => {
    expect(lines({ amount: '40.00', splits: [split('Robin', '-40.00')] })).toEqual({
      rows: ['Robin paid you back: €40.00', 'Total: €40.00'],
      people: '1 person',
    });
  });

  it('keeps the rest of a payment apart from what was paid back', () => {
    expect(
      lines({ amount: '100.00', splits: [split('Robin', '-40.00'), split('Sam', '-25.50')] })
    ).toEqual({
      rows: [
        'The rest is yours: €34.50',
        'Robin paid you back: €40.00',
        'Sam paid you back: €25.50',
        'Total: €100.00',
      ],
      people: '3 people',
    });
  });

  it('still says they owe you when you paid', () => {
    expect(lines({ amount: '-90.00', splits: [split('Robin', '30.00')] })).toEqual({
      rows: ['You: €60.00', 'Robin owes you: €30.00', 'Total: €90.00'],
      people: '2 people',
    });
  });
});
