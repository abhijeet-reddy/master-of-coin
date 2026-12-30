import { useQuery, useQueryClient } from '@tanstack/react-query';
import { useMemo } from 'react';
import { getAccountsWithArchived } from '@/api/accounts';
import { keys } from '@/api/keys';
import type { Account } from '@/api/types';

export interface AccountCurrencies {
  /** The account's ISO code, or undefined when the account is not known (yet). */
  currencyOf: (accountId: string) => string | undefined;
  /** The lookup is still running, so an undefined currency may yet be found. */
  pending: boolean;
}

/**
 * Currencies by account id, for figures whose API payload names the account but not its
 * currency. Archived accounts are included: their transfers and past sync reports stay visible.
 */
export function useAccountCurrencies(): AccountCurrencies {
  const client = useQueryClient();
  const query = useQuery({
    queryKey: keys.accounts.withArchived,
    queryFn: getAccountsWithArchived,
  });
  // Until the full list is in (or if it fails), the active accounts most pages already hold will do.
  const accounts = query.data ?? client.getQueryData<Account[]>(keys.accounts.all);
  const pending = query.isPending;
  return useMemo(() => {
    const byId = new Map((accounts ?? []).map((a) => [a.id, String(a.currency)]));
    return { currencyOf: (id) => byId.get(id), pending };
  }, [accounts, pending]);
}
