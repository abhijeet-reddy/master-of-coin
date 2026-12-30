/** Every read the people feature makes. Keys come from `api/keys`. */
import { useQuery } from '@tanstack/react-query';
import { useMemo } from 'react';
import { getProviderFriends, listProviders } from '@/api/integrations';
import { keys } from '@/api/keys';
import {
  getBalanceCheck,
  getBalanceChecks,
  getPeople,
  getPerson,
  getPersonSplitConfig,
} from '@/api/people';
import { getTransactions } from '@/api/transactions';
import type { QueryParams } from '@/api/types';
import { balanceOf, type PersonWithBalance } from '@/lib/debtCurrency';
import { useDebtRates } from '@/lib/useDebtBalances';

export { usePeopleWithBalances } from '@/lib/useDebtBalances';

const MINUTE = 60_000;
/** The server's page cap. */
const TX_LIMIT = 1000;

export const usePeople = () => useQuery({ queryKey: keys.people.all, queryFn: getPeople });

export const usePerson = (id: string) =>
  useQuery({ queryKey: keys.people.detail(id), queryFn: () => getPerson(id), enabled: !!id });

/** null when the person is not linked to a split provider. */
export const useSplitConfig = (id: string) =>
  useQuery({
    queryKey: keys.people.splitConfig(id),
    queryFn: () => getPersonSplitConfig(id),
    enabled: !!id,
  });

/** Asks the provider, so it is kept for a while; a transaction write still refreshes it. */
export const useBalanceChecks = (enabled: boolean) =>
  useQuery({
    queryKey: keys.people.balanceChecks,
    queryFn: getBalanceChecks,
    enabled,
    staleTime: 5 * MINUTE,
  });

export const useBalanceCheck = (id: string, enabled: boolean) =>
  useQuery({
    queryKey: keys.people.balanceCheck(id),
    queryFn: () => getBalanceCheck(id),
    enabled,
    staleTime: 5 * MINUTE,
  });

/** Connected providers; the link dialog offers the active ones only. */
export const useSplitProviders = () =>
  useQuery({
    queryKey: [...keys.integrations, 'providers'],
    queryFn: listProviders,
    staleTime: 5 * MINUTE,
  });

export const useProviderFriends = (providerId: string) =>
  useQuery({
    queryKey: [...keys.integrations, 'providers', providerId, 'friends'],
    queryFn: () => getProviderFriends(providerId),
    enabled: !!providerId,
    staleTime: 5 * MINUTE,
  });

/** Every transaction shared with the person, for the debt history. */
export function usePersonHistory(id: string) {
  const params: QueryParams = { person_id: id, limit: TX_LIMIT, offset: 0 };
  const query = useQuery({
    queryKey: keys.transactions.list(params),
    queryFn: () => getTransactions(params),
    enabled: !!id,
  });
  const truncated = !!query.data && query.data.pagination.total > query.data.data.length;
  return { query, truncated };
}

/** One person with a converted balance, and the rates it was converted with. */
export function usePersonWithBalance(id: string) {
  const person = usePerson(id);
  const people = useMemo(() => (person.data ? [person.data] : undefined), [person.data]);
  const rates = useDebtRates(people);
  const data = useMemo<PersonWithBalance | undefined>(
    () =>
      person.data && rates.ready
        ? { ...person.data, balance: balanceOf(person.data.debts, rates.base, rates.rates) }
        : undefined,
    [person.data, rates]
  );
  return { ...person, data, rates };
}
