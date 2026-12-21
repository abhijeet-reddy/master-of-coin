import type { Account } from '@/api/types';
import { DEFAULT_SYNC_RANGE } from '@/lib/syncRange';
import { SyncAction, type ProviderState } from '../lib/accountsModel';
import { useSyncBank, useSyncPortfolio } from './useAccountMutations';

/**
 * The one sync action an account offers ("Sync bank" or "Sync portfolio"), or none.
 * `run` uses the default range; bank syncs also offer `runRange(days)`.
 */
export function useAccountSync(account: Account, provider: ProviderState) {
  const bank = useSyncBank(account, provider.id);
  const portfolio = useSyncPortfolio(account);
  if (provider.sync === SyncAction.Bank) {
    return {
      label: SyncAction.Bank,
      run: () => bank.mutate(DEFAULT_SYNC_RANGE),
      runRange: (days: number) => bank.mutate(days),
      pending: bank.isPending,
    };
  }
  if (provider.sync === SyncAction.Portfolio) {
    return {
      label: SyncAction.Portfolio,
      run: portfolio.start,
      runRange: undefined,
      pending: portfolio.syncing,
    };
  }
  return null;
}
