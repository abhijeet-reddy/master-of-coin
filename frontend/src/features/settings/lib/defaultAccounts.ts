import type { Account } from '@/api/types';

export interface CurrencyAccounts {
  currency: string;
  accounts: Account[];
}

/** Accounts grouped by currency: the default currency first, then by code; names A to Z. */
export function byCurrency(accounts: readonly Account[], first: string): CurrencyAccounts[] {
  const groups = new Map<string, Account[]>();
  for (const a of accounts) {
    const currency = String(a.currency);
    groups.set(currency, [...(groups.get(currency) ?? []), a]);
  }
  return [...groups]
    .map(([currency, list]) => ({
      currency,
      accounts: list.sort((a, b) => a.name.localeCompare(b.name)),
    }))
    .sort(
      (a, b) =>
        Number(b.currency === first) - Number(a.currency === first) ||
        a.currency.localeCompare(b.currency)
    );
}
