import { describe, expect, it } from 'vitest';
import type { Person } from '@/api/types';
import { balanceOf, debtTotals, withBalances } from '@/lib/debtCurrency';
import { debtRows } from '@/features/dashboard/lib/dashboardModel';
import { peopleTotals, personNet } from '@/features/people/lib/peopleModel';

// 1 GBP buys 1.25 USD and 1.2 EUR.
const table = { base: 'GBP', rates: { USD: 0.8, EUR: 5 / 6 } };
const debts = (...rows: [string, string][]) => rows.map(([currency, net]) => ({ currency, net }));

describe('balanceOf', () => {
  it('converts each currency instead of adding them raw', () => {
    const b = balanceOf(debts(['GBP', '10.00'], ['USD', '30.00']), 'GBP', table);
    expect(b.net).toBe(34); // 10 + 30 * 0.8
    expect(b.natives).toEqual([
      { currency: 'USD', amount: 30 },
      { currency: 'GBP', amount: 10 },
    ]);
    expect(b.foreign).toBe(true);
    expect(b.missing).toEqual([]);
  });

  it('reads the direction from the converted figure, not the raw one (#347)', () => {
    // 900 EUR owed to me and 20,000 INR owed by me: raw -19,100, really about +680.
    const rates = { base: 'EUR', rates: { INR: 0.011 } };
    expect(balanceOf(debts(['EUR', '900.00'], ['INR', '-20000.00']), 'EUR', rates).net).toBe(680);
  });

  it('gives exactly the server figure when everything is in the default currency', () => {
    expect(balanceOf(debts(['GBP', '12.34']), 'GBP', null)).toEqual({
      net: 12.34,
      natives: [{ currency: 'GBP', amount: 12.34 }],
      missing: [],
      foreign: false,
    });
    expect(balanceOf([], 'GBP', null).net).toBe(0);
    expect(balanceOf(undefined, 'GBP', null).net).toBe(0);
  });

  it('leaves out currencies with no rate and lists them', () => {
    const b = balanceOf(debts(['GBP', '5.00'], ['JPY', '10.00']), 'GBP', table);
    expect(b.net).toBe(5);
    expect(b.missing).toEqual(['JPY']);
  });

  it('drops currencies that net to zero', () => {
    const b = balanceOf(debts(['GBP', '0.00'], ['USD', '0.00']), 'GBP', table);
    expect(b.natives).toEqual([]);
    expect(b.foreign).toBe(false);
  });
});

describe('totals and rows (people, dashboard, status strip)', () => {
  const people = [
    { id: 'p1', name: 'Ann', debts: debts(['GBP', '10.00'], ['USD', '30.00']) },
    { id: 'p2', name: 'Bo', debts: debts(['EUR', '-6.00']) },
    { id: 'p3', name: 'Cy', debts: debts(['JPY', '7.00']) },
  ] as unknown as Person[];
  const list = withBalances(people, 'GBP', table);

  it('feeds the converted net into the per-person net and the people totals', () => {
    expect(list.map((p) => personNet(p).net)).toEqual([34, -5, 0]);
    expect(peopleTotals(list)).toMatchObject({ owedToMe: 34, iOwe: 5, net: 29, open: 2 });
  });

  it('sums converted balances and names a currency with no rate', () => {
    expect(debtTotals(list.map((p) => p.balance))).toEqual({
      owedToMe: 34,
      iOwe: 5,
      missing: ['JPY'],
    });
  });

  it('ranks dashboard rows by the converted balance', () => {
    expect(debtRows(list).map((r) => [r.id, r.net])).toEqual([
      ['p1', 34],
      ['p2', -5],
    ]);
  });
});
