import { describe, expect, it } from 'vitest';
import type { ParsedTransaction } from '@/api/types';
import type {
  BankImportReport,
  BankImportRequest,
  BankImportStatus,
  BankSyncReport,
} from '@/api/types/bankProvider';
import { bankImportPreload } from '@/features/jobs/lib/bankImport';
import {
  applyEdits,
  buildBankImport,
  buildBulkRequest,
  defaultSelection,
  editSelected,
  importProblems,
  importSummary,
  rowProblem,
} from '@/features/transactions/lib/importModel';

const row = (
  temp_id: string,
  amount: string,
  p: Partial<ParsedTransaction> = {}
): ParsedTransaction => ({
  temp_id,
  title: `Row ${temp_id}`,
  amount,
  date: '2026-09-20',
  is_valid: true,
  is_potential_duplicate: false,
  ...p,
});

const rows = [
  row('a', '-10.00'),
  row('b', '250.00'),
  row('c', '-4.50', { is_potential_duplicate: true }),
  row('d', 'abc', { is_valid: false, validation_errors: ['Bad amount'] }),
];

describe('selection', () => {
  it('starts with valid, non-duplicate rows ticked', () => {
    expect([...defaultSelection(rows)]).toEqual(['a', 'b']);
  });
});

describe('importSummary', () => {
  it('totals only the selected rows', () => {
    expect(importSummary(rows, new Set(['a', 'b']))).toEqual({
      total: 2,
      income: 250,
      expenses: 10,
      duplicates: 0,
      invalid: 0,
    });
  });

  it('reflects edits: a changed amount or sign moves the totals', () => {
    const edited = applyEdits(rows, { a: { amount: '-12.25' }, b: { amount: '-50' } });
    expect(importSummary(edited, new Set(['a', 'b']))).toMatchObject({
      income: 0,
      expenses: 62.25,
    });
  });

  it('counts duplicates and invalid rows among the selection', () => {
    const s = importSummary(applyEdits(rows, { a: { title: '  ' } }), new Set(['a', 'c', 'd']));
    expect(s.duplicates).toBe(1);
    expect(s.invalid).toBe(2);
  });
});

describe('editSelected (#182)', () => {
  it('sets the category on the selected rows only', () => {
    const edits = editSelected({ b: { category_id: 'pay' } }, new Set(['a', 'c']), {
      category_id: 'food',
    });
    expect(applyEdits(rows, edits).map((r) => r.category_id)).toEqual([
      'food',
      'pay',
      'food',
      undefined,
    ]);
  });

  it('keeps the other edits on a row and does not change the edits it was given', () => {
    const before = { a: { title: 'Lunch', category_id: 'old' } };
    expect(editSelected(before, new Set(['a']), { category_id: 'food' })).toEqual({
      a: { title: 'Lunch', category_id: 'food' },
    });
    expect(before).toEqual({ a: { title: 'Lunch', category_id: 'old' } });
  });

  it('clears the category on the selected rows', () => {
    const edits = editSelected(
      { a: { category_id: 'x' }, b: { category_id: 'y' } },
      new Set(['a']),
      {
        category_id: undefined,
      }
    );
    const req = buildBulkRequest('acc', rows, edits, new Set(['a', 'b']));
    expect(req.transactions.map((t) => t.category_id)).toEqual([undefined, 'y']);
  });
});

describe('rowProblem', () => {
  it('names the first problem after editing', () => {
    expect(rowProblem(row('x', '1'))).toBeNull();
    expect(rowProblem(row('x', '1', { title: '' }))).toBe('Title is required');
    expect(rowProblem(row('x', ''))).toBe('Amount is not a number');
    expect(rowProblem(row('x', '1', { date: 'soon' }))).toBe('Date is not valid');
  });
});

describe('buildBulkRequest', () => {
  it('sends edited values for the selected rows in their original order', () => {
    const req = buildBulkRequest(
      'acc',
      rows,
      { b: { title: ' Salary ', notes: ' Sept ' } },
      new Set(['b', 'a'])
    );
    expect(req.account_id).toBe('acc');
    expect(req.transactions).toEqual([
      { account_id: 'acc', title: 'Row a', amount: -10, date: '2026-09-20' },
      { account_id: 'acc', title: 'Salary', amount: 250, date: '2026-09-20', notes: 'Sept' },
    ]);
  });

  it('sends the category picked per row and leaves it out when empty (#182)', () => {
    const req = buildBulkRequest(
      'acc',
      rows,
      { a: { category_id: 'cat-food' }, c: { category_id: undefined } },
      new Set(['a', 'b', 'c'])
    );
    expect(req.transactions[0]).toEqual({
      account_id: 'acc',
      title: 'Row a',
      amount: -10,
      date: '2026-09-20',
      category_id: 'cat-food',
    });
    expect(req.transactions[1]).not.toHaveProperty('category_id');
    expect(req.transactions[2]).not.toHaveProperty('category_id');
  });
});

describe('importProblems', () => {
  const item = (id: string, status: BankImportStatus, error?: string) => ({
    external_transaction_id: id,
    status,
    title: 'As sent',
    error,
  });

  it('names rows as the review shows them, failed ones first (#189)', () => {
    const view = applyEdits(rows, { d: { title: ' Rent ' } });
    const report = {
      summary: {} as BankImportReport['summary'],
      items: [
        item('a', 'created'),
        item('b', 'skipped'),
        item('d', 'failed', 'Its category or the other account no longer exists.'),
        item('gone', 'failed'),
      ],
    };
    expect(importProblems(report, view).map((p) => `${p.name}: ${p.reason}`)).toEqual([
      'Row 4, Rent: Its category or the other account no longer exists.',
      'As sent: Could not be saved.',
      'Row 2, Row b: Already imported, skipped.',
    ]);
  });
});

// #70: v1 rebuilt the bank links by matching created rows on title + date +
// amount and silently dropped them all when one row was edited or two rows
// looked the same, so the next sync re-offered every row.
describe('bank sync import keeps every external id (#70)', () => {
  const ids = (req: BankImportRequest) => req.transactions.map((t) => t.external_transaction_id);
  const fetched = (external_id: string, amount: string, description = 'TESCO STORES') => ({
    external_id,
    date: '2026-12-01',
    amount,
    currency: 'EUR',
    description,
    merchant_name: null,
    already_imported: false,
  });
  const report = {
    job_id: 'j',
    account_id: 'acc',
    bank_provider_id: 'bp',
    transactions: [
      fetched('tl-1', '-12.50'),
      fetched('tl-2', '-12.50'),
      fetched('tl-3', '-3.20', 'CAFE'),
      { ...fetched('tl-old', '-9.99', 'OLD'), already_imported: true },
    ],
  } as unknown as BankSyncReport;

  it('links two identical-looking rows to their own bank transactions', () => {
    const p = bankImportPreload('s1', report)!;
    const req = buildBankImport(p.rows, {}, defaultSelection(p.rows));
    expect(req.transactions).toHaveLength(3);
    expect(ids(req)).toEqual(['tl-1', 'tl-2', 'tl-3']);
  });

  it('keeps the links when categories are set per row and in bulk (#182)', () => {
    const p = bankImportPreload('s1', report)!;
    const picked = new Set(['tl-1', 'tl-3']);
    const edits = editSelected({ 'tl-2': { category_id: 'fun' } }, picked, { category_id: 'food' });
    const req = buildBankImport(p.rows, edits, defaultSelection(p.rows));
    expect(req.transactions.map((t) => t.category_id)).toEqual(['food', 'fun', 'food']);
    expect(ids(req)).toEqual(['tl-1', 'tl-2', 'tl-3']);
  });

  it('keeps the links when the title, amount and date are edited and a row is skipped', () => {
    const p = bankImportPreload('s1', report)!;
    const req = buildBankImport(
      p.rows,
      {
        'tl-2': { title: 'Groceries', amount: '-13.00', date: '2026-12-02' },
        'tl-3': { title: 'Coffee' },
      },
      new Set(['tl-3', 'tl-2'])
    );
    expect(req.transactions.map((t) => [t.title, t.amount, t.date])).toEqual([
      ['Groceries', -13, '2026-12-02'],
      ['Coffee', -3.2, '2026-12-01'],
    ]);
    expect(ids(req)).toEqual(['tl-2', 'tl-3']);
  });
});
