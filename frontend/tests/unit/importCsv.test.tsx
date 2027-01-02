/** Matching the columns of a CSV in the import dialog (#445). Only the HTTP client is fake. */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import React from 'react';
import { MemoryRouter } from 'react-router-dom';
import { apiClient } from '@/api/client';
import type { CsvLayout, StatementRow } from '@/api/types';
import { TooltipProvider } from '@/ui';
import { ImportDialog } from '@/features/transactions/components/dialogs/ImportDialog';

const accounts = [
  { id: 'rupee', name: 'Savings', account_type: 'SAVINGS', currency: 'INR' },
  { id: 'euro', name: 'Current', account_type: 'CHECKING', currency: 'EUR' },
].map((a) => ({ ...a, is_active: true }));

const SAVINGS = `Account statement,,,
Txn Date,Narration,Withdrawal,Deposit
03/12/2026,Rent to landlord,"32,000.00",
05/12/2026,Salary,,"1,25,000.00"
,Total,"32,000.00","1,25,000.00"`;
const CARD = `Date,Merchant,Amount
2026-12-02,Corner Books,"₹1,299.00"
2026-12-05,Night Owl Cinema,"₹1,180.00"
2026-12-08,Skyline Airlines,"-₹1,200.00"`;
// No minus, no Dr or Cr, and no column for it.
const ONE_WAY = `Date,Description,Amount
2026-12-02,Corner Books,"1,299.00"
2026-12-05,PAYMENT RECEIVED. THANK YOU,"5,000.00"
2026-12-08,Cashback Cafe,180.00`;
const FIXED = 'id,time,merchant,type,amount,card\n1,2026-12-02 10:00:00,Inn,Purchase,€-5.00,1';

let layouts: CsvLayout[];
let saved: CsvLayout[];
let checked: { account_id: string; currency: string; rows: StatementRow[] }[];
let posted: string[];
/** Amounts that are in the account already. */
let existing: string[];
let client: QueryClient;

beforeEach(() => {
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
  [layouts, saved, checked, posted, existing] = [[], [], [], [], []];
  vi.spyOn(apiClient, 'get').mockImplementation(((url: string) => {
    const data = { '/accounts': accounts, '/transactions/import/layouts': layouts }[url] ?? [];
    return Promise.resolve({ data, headers: {} });
  }) as never);
  vi.spyOn(apiClient, 'put').mockImplementation((async (_: string, layout: CsvLayout) => {
    saved.push(layout);
    layouts = [layout];
    return { data: null };
  }) as never);
  vi.spyOn(apiClient, 'post').mockImplementation((async (url: string, body: unknown) => {
    posted.push(url);
    const rows =
      body instanceof FormData
        ? [{ date: '2026-12-02', title: 'Inn', amount: '-5.00' }]
        : (body as (typeof checked)[0]).rows;
    if (!(body instanceof FormData)) checked.push(body as (typeof checked)[0]);
    const transactions = rows.map((r, i) => ({
      ...r,
      temp_id: `r${i}`,
      date: `${r.date}T12:00:00Z`,
      is_valid: true,
      is_potential_duplicate: existing.includes(r.amount),
    }));
    return { data: { success: true, data: { transactions } } };
  }) as never);
});

afterEach(() => {
  cleanup();
  client.clear();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

function open(accountId = 'rupee') {
  client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <TooltipProvider>
        <MemoryRouter>
          <ImportDialog open onOpenChange={() => {}} accountId={accountId} />
        </MemoryRouter>
      </TooltipProvider>
    </QueryClientProvider>
  );
}
const choose = (text: string) =>
  fireEvent.change(screen.getByLabelText('PDF or CSV file'), {
    target: { files: [new File([text], 'december.csv', { type: 'text/csv' })] },
  });
const button = (name: string | RegExp) => screen.getByRole('button', { name }) as HTMLButtonElement;
const press = async (name: string | RegExp) =>
  fireEvent.click(await screen.findByRole('button', { name }));
const preview = () =>
  within(screen.getByRole('region', { name: 'In MOC' }))
    .getAllByRole('listitem')
    .map((li) => li.textContent);
async function pick(column: RegExp, name: string) {
  fireEvent.keyDown(screen.getByRole('combobox', { name: column }), { key: 'Enter' });
  fireEvent.keyDown(await screen.findByRole('option', { name }), { key: 'Enter' });
}

describe('a CSV with new columns', () => {
  it('asks which way the dates read, then reviews and remembers the columns', async () => {
    open();
    choose(SAVINGS);
    await screen.findByText('New columns');
    await press('Match columns');
    expect(button('Review rows').disabled).toBe(true);
    expect(screen.getByText('Skipped 1 line above the column names.')).toBeTruthy();
    expect(preview()[0]).toBe('Which day?Rent to landlord-₹32,000.00');

    fireEvent.click(screen.getByLabelText('3 December'));
    expect(preview()).toEqual([
      '3 Dec 2026Rent to landlord-₹32,000.00',
      '5 Dec 2026Salary+₹125,000.00',
      expect.stringContaining('Line 5 has no date.'),
    ]);
    await press('Review rows');
    await screen.findByText('1 line of the file is not in this list.');
    expect(screen.getByText(/Line 5 has no date/)).toBeTruthy();
    expect(checked).toEqual([
      {
        account_id: 'rupee',
        currency: 'INR',
        rows: [
          { date: '2026-12-03', title: 'Rent to landlord', amount: '-32000.00' },
          { date: '2026-12-05', title: 'Salary', amount: '125000.00' },
        ],
      },
    ]);
    await waitFor(() =>
      expect(saved).toEqual([
        {
          header: ['txn date', 'narration', 'withdrawal', 'deposit'],
          columns: {
            date: 0,
            date_order: 'dmy',
            description: 1,
            amounts: { kind: 'two', money_out: 2, money_in: 3 },
          },
        },
      ])
    );

    // Back leads to the columns, where the choice still is.
    await press('Back');
    expect((screen.getByLabelText('3 December') as HTMLInputElement).checked).toBe(true);
  });

  it('opens the next file with the same columns in the review, and can change them', async () => {
    open();
    choose(SAVINGS);
    await press('Match columns');
    fireEvent.click(screen.getByLabelText('3 December'));
    await press('Review rows');
    await waitFor(() => expect(saved).toHaveLength(1));
    cleanup();

    open();
    choose(SAVINGS.replace('03/12/2026', '04/12/2026'));
    await screen.findByText('Columns as last time');
    expect(
      screen.getByText('Txn Date, Narration, Withdrawal, Deposit. 2 rows, 1 line left out')
    ).toBeTruthy();
    expect(button('Review rows').disabled).toBe(false);

    await press('Change, now Columns as last time');
    fireEvent.click(screen.getByLabelText('12 April'));
    await press('Back');
    await screen.findByText('Columns changed');
    await press('Review rows');
    await screen.findByLabelText('Title, row 1');
    expect(checked[1].rows[0].date).toBe('2026-04-12');
    await waitFor(() => expect(saved[1].columns.date_order).toBe('mdy'));
  });

  it('follows every choice in the preview', async () => {
    open();
    choose(CARD);
    await press('Match columns');
    expect(preview()).toEqual([
      '2 Dec 2026Corner Books-₹1,299.00',
      '5 Dec 2026Night Owl Cinema-₹1,180.00',
      '8 Dec 2026Skyline Airlines+₹1,200.00',
    ]);
    fireEvent.click(screen.getByLabelText('Money in'));
    expect(preview()[0]).toBe('2 Dec 2026Corner Books+₹1,299.00');
    await pick(/Description column/, 'Date');
    expect(preview()[0]).toMatch(/2026-12-02\+/);

    fireEvent.click(screen.getByLabelText('In and out'));
    expect(button('Review rows').disabled).toBe(true);
    await pick(/Money out/, 'Amount');
    await pick(/Money in/, 'Amount');
    expect(screen.getByText('Money out and money in can’t be the same column.')).toBeTruthy();
    expect(button('Review rows').disabled).toBe(true);
  });

  it('keeps a file in another currency out of the account', async () => {
    open('euro');
    choose(CARD);
    await press('Match columns');
    await screen.findByText(
      'The amounts in this file are in INR, but Current is an EUR account. Pick an INR account.'
    );
    expect(button('Review rows').disabled).toBe(true);
    expect(checked).toEqual([]);
  });

  it('still reads the file when the remembered columns can’t be loaded', async () => {
    vi.mocked(apiClient.get).mockImplementation(((url: string) =>
      url === '/accounts'
        ? Promise.resolve({ data: accounts, headers: {} })
        : Promise.reject(new Error('down'))) as never);
    open();
    choose(CARD);
    expect(await screen.findByText('New columns')).toBeTruthy();
  });

  it('says so when there is nothing to import in the file', async () => {
    open();
    choose('name,city\nA,B');
    expect(await screen.findByText(/No line in it has both a date and an amount/)).toBeTruthy();
    expect(button('Review rows').disabled).toBe(true);
  });
});

describe('a CSV that doesn’t say which rows are money in', () => {
  const NOTICE = /This file doesn’t say which rows are money in/;
  const amounts = () =>
    [1, 2, 3].map((n) => (screen.getByLabelText(`Amount, row ${n}`) as HTMLInputElement).value);
  const tick = (name: RegExp) => fireEvent.click(screen.getByRole('checkbox', { name }));

  it('says so in the matching step, and changes only the rows the user ticks', async () => {
    open();
    choose(ONE_WAY);
    await press('Match columns');
    expect(screen.getByText(NOTICE).textContent).toMatch(
      /They all count as money out\. 2 rows read like money in\. You pick in the review\.$/
    );
    await press('Review rows');
    await screen.findByText(NOTICE);
    expect(amounts()).toEqual(['-1299.00', '-5000.00', '-180.00']);

    tick(/PAYMENT RECEIVED/);
    await waitFor(() => expect(amounts()).toEqual(['-1299.00', '5000.00', '-180.00']));
    expect(checked[1].rows).toEqual([
      { date: '2026-12-05', title: 'PAYMENT RECEIVED. THANK YOU', amount: '5000.00' },
    ]);
    tick(/PAYMENT RECEIVED/);
    await waitFor(() => expect(amounts()).toEqual(['-1299.00', '-5000.00', '-180.00']));

    tick(/All of them/);
    await waitFor(() => expect(amounts()).toEqual(['-1299.00', '5000.00', '180.00']));
    tick(/All of them/);
    await waitFor(() => expect(amounts()).toEqual(['-1299.00', '-5000.00', '-180.00']));
  });

  it('says so too when the columns are remembered', async () => {
    const columns = {
      date: 0,
      date_order: null,
      description: 1,
      amounts: { kind: 'one', column: 2, plain: 'out', direction_column: null },
    };
    layouts = [{ header: ['date', 'description', 'amount'], columns } as CsvLayout];
    open();
    choose(ONE_WAY);
    await screen.findByText('Columns as last time');
    await press('Review rows');
    await screen.findByText(NOTICE);
    expect(amounts()).toEqual(['-1299.00', '-5000.00', '-180.00']);
    expect(screen.getByRole('checkbox', { name: /PAYMENT RECEIVED/ })).toBeTruthy();
  });

  it('looks for duplicates again, by the new amount', async () => {
    existing = ['5000.00'];
    open();
    choose(ONE_WAY);
    await press('Match columns');
    await press('Review rows');
    const row = async () => (await screen.findByLabelText('Import row 2')).dataset.state;
    expect(await row()).toBe('checked');
    tick(/PAYMENT RECEIVED/);
    await screen.findByText(/1 row looks like a transaction you already have/);
    expect(await row()).toBe('unchecked');
    tick(/PAYMENT RECEIVED/);
    await waitFor(async () => expect(await row()).toBe('checked'));
  });

  it('leaves the rows alone when they can’t be checked', async () => {
    open();
    choose(ONE_WAY);
    await press('Match columns');
    await press('Review rows');
    await screen.findByText(NOTICE);
    vi.mocked(apiClient.post).mockRejectedValueOnce(new Error('No connection'));
    tick(/PAYMENT RECEIVED/);
    await screen.findByText('No connection');
    expect(amounts()[1]).toBe('-5000.00');
  });

  it('says nothing when one amount has a minus', async () => {
    open();
    choose(ONE_WAY.replace('"5,000.00"', '"-5,000.00"'));
    await press('Match columns');
    expect(screen.queryByText(NOTICE)).toBeNull();
    await press('Review rows');
    await screen.findByLabelText('Amount, row 1');
    expect(amounts()).toEqual(['-1299.00', '5000.00', '-180.00']);
    expect(screen.queryByText(NOTICE)).toBeNull();
    expect(screen.queryByRole('region', { name: 'Money in or out' })).toBeNull();
  });
});

it('sends a CSV in the fixed layout as before, without questions', async () => {
  open('euro');
  choose(FIXED);
  await screen.findByText('CSV file');
  await press('Review rows');
  await screen.findByLabelText('Title, row 1');
  expect(posted).toEqual(['/transactions/import/parse']);
  expect(saved).toEqual([]);
});
