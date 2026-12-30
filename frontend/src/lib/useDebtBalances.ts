/**
 * People with their debts converted into the default currency. Shared by People, the
 * dashboard and the status strip, so all three show the same figures from one set of queries.
 */
import { useQuery } from '@tanstack/react-query';
import { useMemo } from 'react';
import { keys } from '@/api/keys';
import { getPeople } from '@/api/people';
import type { Person } from '@/api/types';
import { withBalances, type PersonWithBalance } from './debtCurrency';
import type { RateTable } from './fx';
import { usePreferences } from './preferences';
import { useRates } from './useRates';

export interface DebtRates {
  base: string;
  rates: RateTable | null;
  /**
   * False until the first answer about rates, when someone's debt needs one, so "No rate"
   * never flashes before the figure. A failed read counts as an answer.
   */
  ready: boolean;
}

/** The rates these people's debts need; none are fetched when all are in the default currency. */
export function useDebtRates(people: readonly Pick<Person, 'debts'>[] | undefined): DebtRates {
  const { prefs } = usePreferences();
  const base = prefs.default_currency;
  const foreign = !!people?.some((p) => p.debts?.some((d) => d.currency !== base));
  const { data, failureCount } = useRates(base, foreign);
  const ready = !foreign || !!data || failureCount > 0;
  return useMemo(() => ({ base, rates: data ?? null, ready }), [base, data, ready]);
}

/** The people list, each with a balance converted into the default currency. */
export function usePeopleWithBalances() {
  const people = useQuery({ queryKey: keys.people.all, queryFn: getPeople });
  const { base, rates, ready } = useDebtRates(people.data);
  const data = useMemo<PersonWithBalance[] | undefined>(
    () => (people.data && ready ? withBalances(people.data, base, rates) : undefined),
    [people.data, base, rates, ready]
  );
  return { ...people, data, isPending: people.isPending || (!people.isError && !ready) };
}
