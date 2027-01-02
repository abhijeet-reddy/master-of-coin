/** The file step of the import dialog with a PDF (#444). Only the HTTP client is fake. */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import React from 'react';
import { MemoryRouter } from 'react-router-dom';
import { apiClient } from '@/api/client';
import { TooltipProvider } from '@/ui';
import { ImportDialog } from '@/features/transactions/components/dialogs/ImportDialog';

const accounts = [
  { id: 'card', name: 'Everyday card', account_type: 'CREDIT_CARD', currency: 'INR' },
  { id: 'euro', name: 'Current', account_type: 'CHECKING', currency: 'EUR' },
].map((a) => ({ ...a, is_active: true }));
const statement = {
  bank: 'sbi_card',
  currency: 'INR',
  from: '2026-11-11',
  to: '2026-12-10',
  rows: [
    { date: '2026-11-18', title: 'Payment received', amount: '5000.00' },
    { date: '2026-11-20', title: 'Paper Lane Stationers', amount: '-1499.00' },
  ],
  totals: { opening: '5000.00', credits: '5000.00', debits: '1499.00', closing: '1499.00' },
};
const problem = (code: string, message = 'In words.') => ({ problem: { code, message } });

/** Answers to reading the file, by the fields sent with it. */
let read: (sent: { password: string | null; bank: string | null }) => unknown;
let sent: string[];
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
  sent = [];
  vi.spyOn(apiClient, 'get').mockImplementation(((url: string) =>
    Promise.resolve({ data: url === '/accounts' ? accounts : [], headers: {} })) as never);
  vi.spyOn(apiClient, 'post').mockImplementation((async (url: string, body: unknown) => {
    sent.push(url);
    if (body instanceof FormData && url.endsWith('/statement')) {
      const field = (name: string) => body.get(name) as string | null;
      return { data: await read({ password: field('password'), bank: field('bank') }) };
    }
    const { rows } = body as typeof statement;
    const transactions = rows.map((r, i) => ({
      ...r,
      temp_id: `r${i}`,
      date: `${r.date}T12:00:00Z`,
      is_valid: true,
      is_potential_duplicate: false,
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

function open(accountId = 'card') {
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
const choose = (name = 'december.pdf', type = 'application/pdf', size = 10) => {
  const file = new File(['x'], name, { type });
  Object.defineProperty(file, 'size', { value: size });
  fireEvent.change(screen.getByLabelText('PDF or CSV file'), { target: { files: [file] } });
};
const button = (name: string | RegExp) => screen.getByRole('button', { name }) as HTMLButtonElement;
const review = () => button('Review rows');

describe('importing a PDF statement', () => {
  it('lists the supported banks before a file is chosen', () => {
    open();
    expect(screen.getByText(/American Express India, .* and Yes Bank/)).toBeTruthy();
    expect(review().disabled).toBe(true);
  });

  it('shows the bank, dates and rows, then checks them in the review', async () => {
    read = () => ({ statement });
    open();
    choose();
    await screen.findByText('SBI Card');
    expect(screen.getByText('Credit card, 11 Nov to 10 Dec 2026. 2 rows')).toBeTruthy();
    fireEvent.click(review());
    await screen.findByText(/add up to the statement’s closing balance/);
    expect(sent).toEqual(['/transactions/import/statement', '/transactions/import/check']);

    fireEvent.change(screen.getByLabelText('Amount, row 2'), { target: { value: '-1400.00' } });
    const check = await screen.findByRole('region', { name: 'Balance check' });
    expect(check.textContent).toMatch(/₹99\.00 off the statement’s closing balance/);
    expect(check.textContent).toMatch(/₹99\.00 missing/);
    expect(button('Import 2 rows').disabled).toBe(false);
  });

  it('reads it as another bank, and goes back to the recognised one', async () => {
    read = ({ bank }) => (bank ? problem('not_this_bank') : { statement });
    open();
    choose();
    fireEvent.click(await screen.findByRole('button', { name: 'Change, now SBI Card' }));
    expect(review().disabled).toBe(true);
    fireEvent.keyDown(screen.getByRole('combobox', { name: /Read this file as/ }), {
      key: 'Enter',
    });
    fireEvent.keyDown(await screen.findByRole('option', { name: /HDFC Bank/ }), { key: 'Enter' });
    await screen.findByText(/No HDFC Bank rows in this file. It looks like SBI Card/);
    expect(review().disabled).toBe(true);
    fireEvent.click(button('Use SBI Card'));
    expect(await screen.findByText('SBI Card')).toBeTruthy();
    expect(review().disabled).toBe(false);
  });

  it('asks for a password until one opens the file', async () => {
    read = ({ password }) =>
      password === 'sesame'
        ? { statement }
        : problem(password === null ? 'locked' : 'wrong_password');
    open();
    choose();
    const type = async (value: string) => {
      const field = await screen.findByLabelText('Password');
      fireEvent.change(field, { target: { value } });
      fireEvent.click(button('Unlock'));
    };
    await type('nope');
    await screen.findByText(/didn’t open the file/);
    expect(document.activeElement).toBe(screen.getByLabelText('Password'));
    await type('sesame');
    await screen.findByText('SBI Card');
    expect(review().disabled).toBe(false);
  });

  it('can leave a locked file', async () => {
    read = () => problem('locked');
    open();
    choose();
    fireEvent.click(await screen.findByRole('button', { name: 'Choose another file' }));
    expect(screen.getByLabelText('PDF or CSV file')).toBeTruthy();
  });

  it('says what it can read when it doesn’t recognise the file', async () => {
    read = () => problem('not_recognised');
    open();
    choose();
    await screen.findByText('MOC doesn’t recognise this PDF');
    expect(screen.getByText(/It reads credit card statements from American/)).toBeTruthy();
    expect(review().disabled).toBe(true);
  });

  it('says why when reading fails', async () => {
    read = () => problem('damaged', 'This file is damaged.');
    open();
    choose();
    expect(await screen.findByText(/This file is damaged/)).toBeTruthy();
  });

  it.each([
    ['too large', 'december.pdf', 5 * 1024 * 1024 + 1, /larger than 5 MB/],
    ['another kind of file', 'photo.png', 10, /reads PDF and CSV files/],
  ])('sends nothing that is %s', async (_, name, size, message) => {
    open();
    choose(name, '', size);
    await screen.findByText(message);
    expect(sent).toEqual([]);
  });

  it('keeps a rupee statement out of a euro account', async () => {
    read = () => ({ statement });
    open('euro');
    choose();
    await screen.findByText(/is in INR, but Current is an EUR account/);
    expect(review().disabled).toBe(true);
  });

  it('forgets a file that is taken away while it is read', async () => {
    let answer = (_: unknown) => {};
    read = () => new Promise((resolve) => (answer = resolve));
    open();
    choose();
    await screen.findByText(/Reading the file/);
    fireEvent.click(button('Remove file'));
    answer({ statement });
    await waitFor(() => expect(screen.getByLabelText('PDF or CSV file')).toBeTruthy());
    expect(screen.queryByText('SBI Card')).toBeNull();
  });
});
