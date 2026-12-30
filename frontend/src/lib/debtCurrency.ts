/**
 * Debts per currency. The server totals a person's splits in each currency and never adds
 * currencies together; here those totals are converted into the user's default.
 */
import type { CurrencyDebt, Person } from '@/api/types';
import { convert, type RateTable } from '@/lib/fx';
import { toNumber } from '@/lib/format';

/** Round to cents. */
export const round2 = (n: number) => Math.round(n * 100) / 100;

export interface NativeAmount {
  currency: string;
  amount: number;
}

export interface DebtBalance {
  /** Signed, in the default currency: positive means they owe me. */
  net: number;
  /** The same debt in the currencies it was made in, largest first. Settled currencies are left out. */
  natives: NativeAmount[];
  /** Currencies with no rate; left out of `net` rather than added unconverted. */
  missing: string[];
  /** More than one currency, or one that is not the default. */
  foreign: boolean;
}

/** One person's balance in the default currency. */
export function balanceOf(
  debts: readonly Pick<CurrencyDebt, 'currency' | 'net'>[] | undefined,
  base: string,
  table: RateTable | null | undefined
): DebtBalance {
  const natives: NativeAmount[] = [];
  const missing: string[] = [];
  let net = 0;
  for (const { currency, net: raw } of debts ?? []) {
    const amount = round2(toNumber(raw));
    if (Math.abs(amount) < 0.005) continue;
    natives.push({ currency, amount });
    const v = convert(amount, currency, base, table);
    if (v === null) missing.push(currency);
    else net += v;
  }
  natives.sort((a, b) => Math.abs(b.amount) - Math.abs(a.amount));
  const foreign = natives.some((n) => n.currency !== base);
  return { net: round2(net), natives, missing, foreign };
}

export type PersonWithBalance = Person & { balance: DebtBalance };

/** Attach a converted balance to every person. */
export function withBalances(
  people: readonly Person[],
  base: string,
  table: RateTable | null | undefined
): PersonWithBalance[] {
  return people.map((p) => ({ ...p, balance: balanceOf(p.debts, base, table) }));
}

export interface DebtTotals {
  /** Sum of positive balances, in the default currency. */
  owedToMe: number;
  /** Sum of negative balances as a positive number, in the default currency. */
  iOwe: number;
  /** Currencies left out for want of a rate. */
  missing: string[];
}

/** Totals across people from their converted balances. */
export function debtTotals(balances: readonly DebtBalance[]): DebtTotals {
  let owedToMe = 0;
  let iOwe = 0;
  const missing = new Set<string>();
  for (const b of balances) {
    if (b.net > 0) owedToMe += b.net;
    else iOwe -= b.net;
    for (const m of b.missing) missing.add(m);
  }
  return { owedToMe: round2(owedToMe), iOwe: round2(iOwe), missing: [...missing].sort() };
}
