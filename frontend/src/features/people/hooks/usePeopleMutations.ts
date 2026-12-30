/**
 * Person writes. A link also decides how a split group compares with its provider group.
 * A new or deleted person has no transactions, a renamed one
 * shows up in split names, and settling adds a transaction.
 */
import { useMutation, useQueryClient, type QueryClient } from '@tanstack/react-query';
import { keys } from '@/api/keys';
import {
  createPerson,
  deletePerson,
  deletePersonSplitConfig,
  setPersonSplitConfig,
  settleDebt,
  updatePerson,
} from '@/api/people';
import type { Person } from '@/api/types';
import { toast } from '@/ui';
import { buildPersonCreate, buildPersonUpdate, type PersonFormValues } from '../forms/personForm';
import { buildSettleRequest, type SettleFormValues } from '../forms/settleForm';

function refresh(qc: QueryClient, also: readonly (readonly unknown[])[] = []) {
  for (const k of [keys.people.all, ...also]) void qc.invalidateQueries({ queryKey: k });
}

export function useSavePerson(before: Person | undefined) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (v: PersonFormValues): Promise<Person> =>
      before
        ? updatePerson(before.id, buildPersonUpdate(v, before))
        : createPerson(buildPersonCreate(v)),
    onSuccess: (saved) => {
      refresh(qc, before ? [keys.transactions.all] : []);
      toast.success(before ? 'Person saved' : 'Person added', { description: saved.name });
    },
  });
}

export function useDeletePerson() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (p: Person) => deletePerson(p.id),
    onSuccess: (_v, p) => {
      qc.removeQueries({ queryKey: keys.people.detail(p.id) });
      refresh(qc);
      toast.success('Person deleted', { description: p.name });
    },
  });
}

export function useSettle(person: Person) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (v: SettleFormValues) => settleDebt(person.id, buildSettleRequest(v)),
    onSuccess: () => {
      refresh(qc, [keys.transactions.all, keys.accounts.all, keys.analytics.all, keys.budgets.all]);
      toast.success('Debt settled', { description: person.name });
    },
  });
}

export function useLinkSplit(person: Person) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (v: { split_provider_id: string; external_user_id: string }) =>
      setPersonSplitConfig(person.id, v),
    onSuccess: (config) => {
      qc.setQueryData(keys.people.splitConfig(person.id), config);
      refresh(qc, [keys.splitGroups.all]);
      toast.success('Split provider linked', { description: person.name });
    },
  });
}

export function useUnlinkSplit(person: Person) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: () => deletePersonSplitConfig(person.id),
    onSuccess: () => {
      qc.setQueryData(keys.people.splitConfig(person.id), null);
      refresh(qc, [keys.splitGroups.all]);
      toast.success('Split provider unlinked', { description: person.name });
    },
  });
}
