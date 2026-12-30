import { describe, expect, it } from 'vitest';
import { convert, rateBetween, sumConverted, type RateTable } from '@/lib/fx';

const table: RateTable = { base: 'EUR', rates: { USD: 0.9, GBP: 1.175, INR: 0.00926 } };

describe('fx', () => {
  it('returns 1 for the same currency, even without a table', () => {
    expect(rateBetween('EUR', 'EUR', null)).toBe(1);
  });
  it("multiplies by the server's rate into the base (#297)", () => {
    expect(rateBetween('GBP', 'EUR', table)).toBe(1.175);
    // Inverting the EUR table gave 1762.43 and 4627.49.
    expect(convert('1500', 'GBP', 'EUR', table)).toBeCloseTo(1762.5, 6);
    expect(convert(500_000, 'INR', 'EUR', table)).toBeCloseTo(4630, 6);
  });
  it('never inverts a rate to convert out of the base', () => {
    expect(rateBetween('EUR', 'GBP', table)).toBeNull();
    expect(rateBetween('GBP', 'USD', table)).toBeNull();
  });
  it('returns null rather than 0 when a rate is missing', () => {
    expect(rateBetween('JPY', 'EUR', table)).toBeNull();
    expect(convert(10, 'USD', 'EUR', null)).toBeNull();
  });
  it('sums mixed currencies and lists the missing ones', () => {
    const { total, missing } = sumConverted(
      [
        { amount: '100', currency: 'EUR' },
        { amount: '110', currency: 'USD' },
        { amount: '5', currency: 'JPY' },
      ],
      'EUR',
      table
    );
    expect(total).toBeCloseTo(199);
    expect(missing).toEqual(['JPY']);
  });
});
