import type { Transaction } from '@/api/types';

/** The parts of a transaction that say which currency it is in. */
export type TxCurrencySource = Pick<Transaction, 'account_id' | 'debt_metadata'>;

/**
 * A transaction's currency: its own when someone else paid, else its account's. Rows someone
 * else paid sit on a hidden account that `GET /accounts` leaves out, so looking the account up
 * finds nothing (#350). Undefined when the account is not known.
 */
export const txCurrency = (
  tx: TxCurrencySource,
  currencyOf: (accountId: string) => string | undefined
): string | undefined => tx.debt_metadata?.currency ?? currencyOf(tx.account_id);

/** Whether someone else paid any of these in a currency other than `base`, so rates are needed. */
export const hasForeignDebt = (
  rows: readonly TxCurrencySource[] | undefined,
  base: string
): boolean => !!rows?.some((tx) => tx.debt_metadata && tx.debt_metadata.currency !== base);
