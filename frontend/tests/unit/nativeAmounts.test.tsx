import { cleanup, render } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { NativeAmounts } from '@/features/people/components/NativeAmounts';
import { balanceOf } from '@/lib/debtCurrency';

/** The line under a balance says which way each currency runs when they differ (#353). */

const RATES = { base: 'EUR', rates: { INR: 0.01, USD: 0.9 } };

/** The lines shown for debts given as `[currency, net]`, with EUR as the default. */
function lines(...debts: [string, string][]): (string | null)[] {
  const balance = balanceOf(
    debts.map(([currency, net]) => ({ currency, net })),
    'EUR',
    RATES
  );
  const { container } = render(<NativeAmounts balance={balance} />);
  return [...(container.firstElementChild?.children ?? [])].map((line) => line.textContent);
}

afterEach(cleanup);

describe('amounts per currency under a balance', () => {
  it('names each direction when the currencies run opposite ways', () => {
    expect(lines(['EUR', '1000.00'], ['INR', '-20000.00'])).toEqual([
      'Owes you €1,000.00',
      'You owe ₹20,000.00',
    ]);
  });

  it('adds up only currencies that run the same way', () => {
    expect(lines(['EUR', '1000.00'], ['INR', '-20000.00'], ['USD', '50.00'])).toEqual([
      'Owes you €1,000.00 + $50.00',
      'You owe ₹20,000.00',
    ]);
  });

  it('stays one plain line when they all run the same way', () => {
    expect(lines(['EUR', '1000.00'], ['INR', '20000.00'])).toEqual(['₹20,000.00 + €1,000.00']);
    expect(lines(['EUR', '-1000.00'], ['INR', '-20000.00'])).toEqual(['₹20,000.00 + €1,000.00']);
    expect(lines(['INR', '-20000.00'])).toEqual(['₹20,000.00']);
  });

  it('ignores a settled currency when deciding whether directions differ', () => {
    expect(lines(['EUR', '0.00'], ['INR', '-20000.00'])).toEqual(['₹20,000.00']);
  });

  it('names the direction of a currency that has no rate', () => {
    expect(lines(['EUR', '1000.00'], ['GBP', '-300.00'])).toEqual([
      'Owes you €1,000.00',
      'You owe £300.00',
      'No rate for GBP',
    ]);
  });

  it('shows nothing when everything is in the default currency', () => {
    expect(lines(['EUR', '1000.00'])).toEqual([]);
  });
});
