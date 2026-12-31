/** Reads and writes of vesting schedules. */
import { useMutation, useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query';
import { answerVest, getDueVests, setSchedule } from '@/api/holdings';
import { toApiError } from '@/api/client';
import { keys } from '@/api/keys';
import type { AccountHoldings, DueVest, VestAnswer, VestRequest } from '@/api/types';
import { refreshAccounts } from './useAccountMutations';

const HOUR = 3_600_000;

/** The vests to ask about. Read again now and then: a day can come while the app is open. */
export const useDueVests = () =>
  useQuery({ queryKey: keys.accounts.dueVests, queryFn: getDueVests, refetchInterval: HOUR });

function store(qc: QueryClient, accountId: string, now: AccountHoldings) {
  qc.setQueryData(keys.accounts.holdings(accountId), now);
  refreshAccounts(qc);
}

export function useAnswerVest(vest: Pick<DueVest, 'id' | 'account_id'>) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (answer: VestAnswer) => answerVest(vest.id, answer),
    onSuccess: (now) => store(qc, vest.account_id, now),
    // Answered in another window: what is on show is out of date.
    onError: (e) => {
      if (toApiError(e).status === 409) refreshAccounts(qc);
    },
  });
}

export function useSetSchedule(accountId: string, holdingId: string) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (vests: VestRequest[]) => setSchedule(holdingId, vests),
    onSuccess: (now) => store(qc, accountId, now),
    onError: (e) => {
      if (toApiError(e).status === 409) refreshAccounts(qc);
    },
  });
}
