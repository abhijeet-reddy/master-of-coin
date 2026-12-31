import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { MemoryRouter, Route, Routes } from 'react-router-dom';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { apiClient } from '@/api/client';
import { PeoplePage } from '@/features/people/pages/PeoplePage';
import { PersonDetailPage } from '@/features/people/pages/PersonDetailPage';
import { TooltipProvider } from '@/ui';

/** Debts arrive per currency, and nothing on the people pages settles them (#347). */

const robin = {
  id: 'p1',
  name: 'Robin',
  transaction_count: 2,
  debts: [
    { currency: 'EUR', owes_me: '900.00', i_owe: '0.00', net: '900.00' },
    { currency: 'INR', owes_me: '0.00', i_owe: '20000.00', net: '-20000.00' },
  ],
};

/** Robin paid in rupees: the row is on a hidden account that GET /accounts leaves out. */
const history = [
  {
    id: 't2',
    account_id: 'hidden',
    title: 'Trip to Goa',
    amount: '-20000.00',
    date: '2026-12-02T12:00:00Z',
    splits: [{ id: 's2', person_id: 'p1', amount: '-20000.00' }],
    debt_metadata: {
      payer_person_id: 'p1',
      payer_person_name: 'Robin',
      currency: 'INR',
      total_cost: '20000.00',
    },
  },
  {
    id: 't1',
    account_id: 'a1',
    title: 'Holiday flat',
    amount: '-1800.00',
    date: '2026-12-01T12:00:00Z',
    splits: [{ id: 's1', person_id: 'p1', amount: '900.00' }],
  },
];

let answerRates: (rates: Record<string, string>) => void;
let requested: string[];

beforeEach(() => {
  // Figures count up unless motion is reduced.
  document.documentElement.classList.add('rm');
  requested = [];
  const rates = new Promise((resolve) => {
    answerRates = (table) =>
      resolve({ data: { currency: 'EUR', rates: table, missing: [] }, headers: {} });
  });
  vi.spyOn(apiClient, 'get').mockImplementation(((url: string) => {
    requested.push(url);
    if (url === '/exchange-rates/into') return rates;
    // Not linked to a split provider.
    if (url.endsWith('/split-config'))
      return Promise.reject({ isAxiosError: true, response: { status: 404, data: {} } });
    const data: Record<string, unknown> = {
      '/people': [robin],
      '/people/p1': robin,
      '/transactions': history,
      '/accounts': [{ id: 'a1', name: 'Everyday', currency: 'EUR' }],
    };
    return Promise.resolve({ data: data[url] ?? [], headers: { 'x-total-count': '2' } });
  }) as never);
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  document.documentElement.classList.remove('rm');
});

function open(path: string) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <TooltipProvider>
        <MemoryRouter initialEntries={[path]}>
          <Routes>
            <Route path="/people" element={<PeoplePage />} />
            <Route path="/people/:id" element={<PersonDetailPage />} />
          </Routes>
        </MemoryRouter>
      </TooltipProvider>
    </QueryClientProvider>
  );
}

describe('people with debts in two currencies', () => {
  it('waits for the rate, then shows which way the converted debt runs', async () => {
    open('/people');
    await vi.waitFor(() => expect(requested).toContain('/exchange-rates/into'));
    expect(screen.queryByText('Robin')).toBeNull();
    expect(screen.queryByText(/No rate/)).toBeNull();

    answerRates({ INR: '0.011' });
    const row = (await screen.findByRole('link', { name: 'Robin' })).closest('li')!;
    expect(row.textContent).toContain('Owes you');
    expect(row.textContent).toContain('680.00');
    expect(row.textContent).not.toContain('19,100');
    // The debts come with the people; no page of transactions is read to work them out.
    expect(requested).not.toContain('/transactions');
  });

  it.each(['/people', '/people/p1'])('says which way each currency runs on %s', async (path) => {
    answerRates({ INR: '0.011' });
    open(path);
    expect(await screen.findByText('Owes you €900.00')).toBeTruthy();
    expect(screen.getByText('You owe ₹20,000.00')).toBeTruthy();
    expect(document.body.textContent).not.toContain('₹20,000.00 + €900.00');
  });

  it('offers no way to settle from the list menu', async () => {
    answerRates({ INR: '0.011' });
    open('/people');
    fireEvent.keyDown(await screen.findByRole('button', { name: 'Actions for Robin' }), {
      key: 'Enter',
    });
    const items = (await screen.findAllByRole('menuitem')).map((i) => i.textContent);
    expect(items).toEqual(['Open details', 'Edit', 'Split provider link', 'Delete']);
  });

  it('lists each currency on the person page, with no settle button', async () => {
    answerRates({ INR: '0.011' });
    open('/people/p1');
    expect(await screen.findByText('By currency')).toBeTruthy();
    expect(document.body.textContent).toContain('680.00');
    expect(document.body.textContent).toContain('20,000.00');
    expect(screen.queryByRole('button', { name: /settle/i })).toBeNull();
  });

  it('walks the history back in the same currency as the balance', async () => {
    answerRates({ INR: '0.011' });
    open('/people/p1');
    const change = (await screen.findByRole('link', { name: 'Trip to Goa' })).closest('li')!;
    expect(change.textContent).toContain('220.00'); // 20,000 x 0.011
    expect(change.textContent).toContain('680.00');
    const summary = screen.getByLabelText('History summary').textContent;
    expect(summary).toContain('+€680.00');
    expect(summary).toContain('Started at€0.00');
  });
});
