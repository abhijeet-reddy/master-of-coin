// #368: payments the bank still has pending, on the account page and in the import review.
import { cleanup, render, screen, within } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { MemoryRouter } from 'react-router-dom';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { keys } from '@/api/keys';
import type {
  BankBalanceResponse,
  BankSyncReport,
  FetchedBankTransaction,
  PendingPayment,
} from '@/api/types/bankProvider';
import { BankDrift } from '@/features/accounts/components/BankDrift';
import { bankDrift, bankVerdict } from '@/features/accounts/lib/accountsModel';
import { bankImportPreload, newAndPending } from '@/features/jobs/lib/bankImport';
import { invalidateAfterWrite } from '@/features/transactions/hooks/useTxMutations';
import { defaultSelection, toggleAllRows } from '@/features/transactions/lib/importModel';
import { TooltipProvider } from '@/ui';

afterEach(cleanup);

const payment = (over: Partial<PendingPayment> = {}): PendingPayment => ({
  title: 'Trainers',
  amount: '-40.00',
  currency: 'EUR',
  date: '2026-12-30T10:00:00Z',
  ledger_transaction: null,
  ...over,
});

function bank(
  comparison: Partial<BankBalanceResponse['comparison']> = {},
  pending: Partial<BankBalanceResponse['pending']> = {}
): BankBalanceResponse {
  return {
    current: '960.00',
    available: '960.00',
    currency: 'EUR',
    updated_at: '2026-12-31T09:05:00',
    comparison: {
      ledger: '1000.00',
      difference: '0.00',
      status: 'IN_SYNC',
      explained_by_pending: false,
      ...comparison,
    },
    pending: {
      status: 'AVAILABLE',
      count: 1,
      total: '-40.00',
      payments: [payment()],
      ...pending,
    },
  };
}

const none = { count: 0, total: '0.00', payments: [] };
const unavailable = (status: 'UNSUPPORTED' | 'FAILED') => ({
  status,
  count: null,
  total: null,
  payments: null,
});

function show(b: BankBalanceResponse) {
  // Figures count up unless motion is reduced.
  document.documentElement.classList.add('rm');
  render(
    <QueryClientProvider client={new QueryClient()}>
      <MemoryRouter>
        <TooltipProvider>
          <BankDrift bank={b} currency="EUR" />
        </TooltipProvider>
      </MemoryRouter>
    </QueryClientProvider>
  );
  return (label: string) =>
    within(screen.getByLabelText('Drift')).queryByText(label)?.parentElement?.textContent;
}

describe('the outcome in words', () => {
  it('takes the figures from the server', () => {
    expect(bankDrift(bank({ difference: '-12.50', status: 'DIFFERENT' }))).toEqual({
      ledger: 1000,
      external: 960,
      difference: -12.5,
      inSync: false,
    });
  });

  it('says in sync, and how much is pending', () => {
    expect(bankVerdict(bank())).toBe('In sync, 1 payment pending');
    expect(bankVerdict(bank({}, { count: 2 }))).toBe('In sync, 2 payments pending');
    expect(bankVerdict(bank({}, none))).toBe('In sync');
    expect(bankVerdict(bank({}, unavailable('UNSUPPORTED')))).toBe('In sync');
  });

  it('never claims in sync when the bank does not tell', () => {
    for (const c of [
      { difference: '0.00', explained_by_pending: true },
      { difference: '-40.00', explained_by_pending: true },
      { difference: '-90.00' },
    ]) {
      const said = bankVerdict(bank({ status: 'UNCERTAIN', ...c }));
      expect(said).not.toMatch(/in sync/i);
      expect(said).toContain("bank doesn't say whether");
    }
  });

  it('names a pending payment as a possible cause only when they are not known', () => {
    const c = { status: 'DIFFERENT', difference: '-40.00' } as const;
    expect(bankVerdict(bank(c, unavailable('FAILED')))).toContain('still has pending');
    expect(bankVerdict(bank(c, none))).not.toContain('pending');
    expect(bankVerdict(bank(c))).toContain('even without the pending payments');
  });
});

describe('the Drift panel of a bank account', () => {
  it('shows the pending total, the list and the time of the bank data', () => {
    const mine = { id: 'tx-1', title: 'New shoes' };
    const stat = show(
      bank({}, { count: 2, payments: [payment({ ledger_transaction: mine }), payment()] })
    );
    expect(stat('Pending')).toMatch(/40\.00.*2 payments/);
    expect(screen.getByText('In sync, 2 payments pending')).toBeTruthy();
    const rows = within(screen.getByRole('list', { name: 'Pending payments' })).getAllByRole(
      'listitem'
    );
    expect(rows).toHaveLength(2);
    expect(rows[1].textContent).toMatch(/Trainers.*30 Dec 2026.*40\.00.*Pending/);
    expect(rows[1].textContent).not.toContain('In your ledger');
    const link = within(rows[0]).getByRole('link', { name: 'New shoes' });
    expect(link.getAttribute('href')).toBe('/transactions/tx-1');
    expect(screen.getByText(/09:05/).closest('p')?.textContent).toMatch(/^Bank data from /);
  });

  it('says so when the payments are not available, and never shows 0', () => {
    const stat = show(
      bank({ status: 'DIFFERENT', difference: '-40.00' }, unavailable('UNSUPPORTED'))
    );
    expect(stat('Pending')).toBeUndefined();
    expect(stat('Bank says')).toContain('960.00');
    expect(screen.getByText('This bank does not share pending payments.')).toBeTruthy();
    cleanup();
    show(bank({}, unavailable('FAILED')));
    expect(screen.getByText('Pending payments could not be loaded.')).toBeTruthy();
  });

  it('counts payments in another currency without adding them up', () => {
    const stat = show(
      bank(
        { status: 'UNCERTAIN', difference: '-40.00' },
        { total: null, payments: [payment({ currency: 'JPY' })] }
      )
    );
    expect(stat('Pending')).toBe('Pending1');
  });

  it('is read again after a transaction is written', () => {
    const qc = new QueryClient();
    const spy = vi.spyOn(qc, 'invalidateQueries');
    qc.setQueryData(keys.bankBalance('p1'), bank());
    invalidateAfterWrite(qc);
    expect(spy).toHaveBeenCalled();
    expect(qc.getQueryState(keys.bankBalance('p1'))?.isInvalidated).toBe(true);
  });
});

describe('importing a pending payment', () => {
  const txn = (external_id: string, over: Partial<FetchedBankTransaction> = {}) => ({
    external_id,
    description: external_id,
    amount: '-4.5',
    date: '2026-12-30',
    already_imported: false,
    pending: false,
    ...over,
  });
  const report = {
    account_id: 'a1',
    transactions: [
      txn('p1', { pending: true }),
      txn('p2', { pending: true, already_imported: true }),
      txn('s1'),
      txn('s2'),
    ],
  } as unknown as BankSyncReport;

  it('lists it unticked, and only the user ticks it', () => {
    const rows = bankImportPreload('sync-1', report)!.rows;
    expect(rows.map((r) => [r.temp_id, !!r.is_pending])).toEqual([
      ['p1', true],
      ['s1', false],
      ['s2', false],
    ]);
    const start = defaultSelection(rows);
    expect([...start]).toEqual(['s1', 's2']);
    expect(toggleAllRows(rows, start, true).has('p1')).toBe(true);
  });

  it('is counted apart from what is new', () => {
    expect(newAndPending(bankImportPreload('sync-1', report)!.rows)).toBe('2 new, 1 pending');
    expect(newAndPending([{}])).toBe('1 new');
    expect(newAndPending([{ is_pending: true }])).toBe('1 pending');
  });
});
