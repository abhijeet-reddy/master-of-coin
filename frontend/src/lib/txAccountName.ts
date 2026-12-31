import type { Transaction } from '@/api/types';

/**
 * What a row says in place of its account. Rows someone else paid sit on a hidden account that
 * `GET /accounts` leaves out, so they name the payer instead (#381).
 */
export const txAccountName = (
  tx: Pick<Transaction, 'debt_metadata'>,
  account: { name: string } | undefined
): string =>
  tx.debt_metadata
    ? `Paid by ${tx.debt_metadata.payer_person_name}`
    : (account?.name ?? 'Unknown account');
