import { describe, expect, it } from 'vitest';
import { StatementBank, type StatementTotals } from '@/api/types';
import {
  BalanceLine,
  checkBalance as check,
  FileKind,
  fileKind,
  SUPPORTED_ACCOUNTS,
  SUPPORTED_CARDS,
} from '@/features/transactions/lib/statement';

const totals = (p: Partial<StatementTotals> = {}): StatementTotals => ({
  opening: '5000.00',
  credits: '5000.00',
  debits: '2319.50',
  closing: '2319.50',
  ...p,
});
const rows = (...amounts: string[]) => amounts.map((amount) => ({ amount }));
/** Against a card statement, which prints no balances between its rows. */
const checkBalance = (own: ReturnType<typeof rows>, printed: StatementTotals) =>
  check(own, { bank: StatementBank.SbiCard, totals: printed, rows: [] });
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

describe('the rows of a bank account against the balances between them (#446)', () => {
  const printed = (...balances: string[]) => ({
    bank: StatementBank.AxisAccount,
    totals: { opening: '1000.00', credits: null, debits: null, closing: balances.at(-1) ?? null },
    rows: balances.map((balance) => ({ date: '', title: '', amount: '', balance })),
  });
  const three = printed('750.00', '1950.00', '1900.00');

  it('adds money in and takes money out off', () => {
    const found = check(rows('-250.00', '1200.00', '-50.00'), three);
    expect(found).toMatchObject({ addsUp: true, by: 0, closing: 1900, rowsOff: [] });
  });

  it('points at the row that was misread', () => {
    const found = check(rows('-250.00', '-1200.00', '-50.00'), three);
    expect(found).toMatchObject({ addsUp: false, by: -2400, rowsOff: [1] });
  });

  it('notices two mistakes that make up for each other', () => {
    const found = check(rows('-200.00', '1150.00', '-50.00'), three);
    expect(found).toMatchObject({ addsUp: false, by: 0, rowsOff: [0, 1] });
  });

  it('does not round, as an account never does', () => {
    expect(check(rows('-250.50'), printed('750.00'))).toMatchObject({ addsUp: false, by: -0.5 });
  });

  it('names its totals for an account', () => {
    const totals = { opening: '1000.00', credits: '0.00', debits: '250.00', closing: '750.00' };
    const found = check(rows('-250.00'), { ...printed('750.00'), totals });
    expect(found?.lines.map((l) => l.label)).toEqual([
      BalanceLine.Opening,
      BalanceLine.MoneyIn,
      BalanceLine.MoneyOut,
      BalanceLine.Closing,
    ]);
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
  expect(SUPPORTED_CARDS).toMatch(/^American Express India, HDFC Bank, .* and Yes Bank$/);
  expect(SUPPORTED_ACCOUNTS).toBe('Axis Bank, HDFC Bank and ICICI Bank');
});
