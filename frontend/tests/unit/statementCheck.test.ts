import { describe, expect, it } from 'vitest';
import type { StatementTotals } from '@/api/types';
import {
  BalanceLine,
  checkBalance,
  FileKind,
  fileKind,
  SUPPORTED_BANKS,
} from '@/features/transactions/lib/statement';

const totals = (p: Partial<StatementTotals> = {}): StatementTotals => ({
  opening: '5000.00',
  credits: '5000.00',
  debits: '2319.50',
  closing: '2319.50',
  ...p,
});
const rows = (...amounts: string[]) => amounts.map((amount) => ({ amount }));
const all = rows('5000.00', '-1499.00', '-820.50');
const off = (check: ReturnType<typeof checkBalance>) =>
  check?.lines.filter((l) => l.off).map((l) => [l.label, l.printed, l.rows]);

describe('the rows against the totals a statement prints (#444)', () => {
  it('adds up', () => {
    expect(checkBalance(all, totals())).toMatchObject({ addsUp: true, by: 0, closing: 2319.5 });
  });

  it('says on which side a row is missing', () => {
    const check = checkBalance(all.slice(0, 2), totals());
    expect(check).toMatchObject({ addsUp: false, by: -820.5 });
    expect(off(check)).toEqual([[BalanceLine.Debits, 2319.5, 1499]]);
  });

  it('points at the closing balance when that is all there is to compare', () => {
    const check = checkBalance(all.slice(1), totals({ credits: null, debits: null }));
    expect(check?.lines.map((l) => l.label)).toEqual([BalanceLine.Opening, BalanceLine.Closing]);
    expect(off(check)).toEqual([[BalanceLine.Closing, 2319.5, 7319.5]]);
  });

  it('notices a purchase and its refund that are both missing', () => {
    const check = checkBalance(all, totals({ credits: '5100.00', debits: '2419.50' }));
    expect(check).toMatchObject({ addsUp: false, by: 0 });
    expect(off(check)).toHaveLength(2);
  });

  it('allows for an amount due rounded to the rupee, and for nothing else', () => {
    expect(checkBalance(all, totals({ closing: '2320.00' }))?.addsUp).toBe(true);
    expect(checkBalance(all, totals({ closing: '2319.70' }))?.addsUp).toBe(false);
  });

  it('counts an amount that is being retyped as nothing', () => {
    expect(checkBalance(rows('5000.00', '-', '-820.50'), totals())?.by).toBe(-1499);
  });

  it('has nothing to say without both balances', () => {
    expect(checkBalance(all, totals({ opening: null }))).toBeNull();
    expect(checkBalance(all, totals({ closing: null }))).toBeNull();
  });
});

it('tells a PDF from a CSV by name, then by type', () => {
  const kind = (name: string, type = '') => fileKind({ name, type });
  expect(kind('December.PDF')).toBe(FileKind.Pdf);
  expect(kind('statement', 'application/pdf')).toBe(FileKind.Pdf);
  expect(kind('export.csv', 'application/vnd.ms-excel')).toBe(FileKind.Csv);
  expect(kind('photo.png', 'image/png')).toBeNull();
});

it('lists the supported banks in words', () => {
  expect(SUPPORTED_BANKS).toMatch(/^American Express India, HDFC Bank, .* and Yes Bank$/);
});
