/**
 * Account writes. Every write refreshes whatever reads account balances:
 * the accounts pages, analytics, budget spending and the ledgers.
 */
import { useMutation, useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query';
import { useEffect, useRef, useState } from 'react';
import { useNavigate } from 'react-router-dom';
import {
  archiveAccount,
  createAccount,
  deleteAccount,
  unarchiveAccount,
  updateAccount,
  updateAccountBalance,
} from '@/api/accounts';
import {
  disconnectProvider as disconnectBank,
  getAuthUrl,
  linkExternalAccount,
  startSync,
} from '@/api/bankProviders';
import { toApiError } from '@/api/client';
import {
  connectProvider,
  disconnectProvider as disconnectBroker,
  getPortfolioSyncJob,
  startPortfolioSync,
  startZerodhaSignIn,
} from '@/api/investmentProviders';
import { keys } from '@/api/keys';
import { AccountType, JobStatus, type Account, type ZerodhaSignInRequest } from '@/api/types';
import { DEFAULT_SYNC_RANGE, syncRange, syncRangeLabel } from '@/lib/syncRange';
import { toastFailure } from '@/lib/toastFailure';
import { toast } from '@/ui';
import {
  buildConnectRequest,
  buildCreateRequest,
  buildUpdateRequest,
  connectRequest,
  type AccountFormValues,
  type BrokerFormValues,
  type ConnectRequest,
} from '../forms/accountForm';
import { portfolioDrift } from '../lib/accountsModel';
import { BROKER_NAME } from '../lib/brokers';
import { rememberBankConnect } from '../lib/bankConnect';

/** People too: a debt is in the currency of the account it was made on, which can be edited. */
const ACCOUNT_ROOTS = [
  keys.accounts.all,
  keys.analytics.all,
  keys.budgets.all,
  keys.transactions.all,
  keys.people.all,
];

export function refreshAccounts(qc: QueryClient, extra: readonly (readonly unknown[])[] = []) {
  for (const k of [...ACCOUNT_ROOTS, ...extra]) void qc.invalidateQueries({ queryKey: k });
}

const fail = (title: string) => (err: unknown) => toastFailure(title, err);

/** Sign in at Zerodha when that is needed. True when the browser is on its way there. */
async function signInToZerodha(request: ZerodhaSignInRequest): Promise<boolean> {
  const { login_url } = await startZerodhaSignIn(request);
  if (login_url) window.location.assign(login_url);
  return !!login_url;
}

/** Connect a provider. True when the browser is leaving for its sign-in page. */
async function connect(request: ConnectRequest): Promise<boolean> {
  if (request.zerodha) return signInToZerodha(request.zerodha);
  await connectProvider(request.key);
  return false;
}

/** Create (then optionally connect a provider) or edit. Resolves to the saved account. */
export function useSaveAccount(before: Account | undefined) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async (v: AccountFormValues) => {
      if (before) {
        const patch = buildUpdateRequest(v, before);
        const saved = Object.keys(patch).length ? await updateAccount(before.id, patch) : before;
        return { saved, connectError: null as string | null, leaving: false };
      }
      const saved = await createAccount(buildCreateRequest(v));
      const request = buildConnectRequest(v, saved.id);
      let connectError: string | null = null;
      let leaving = false;
      if (request) {
        try {
          leaving = await connect(request);
        } catch (err) {
          connectError = toApiError(err).message;
        }
      }
      return { saved, connectError, leaving };
    },
    onSuccess: ({ saved, connectError }) => {
      refreshAccounts(qc, [keys.investmentProviders, keys.preferences]);
      toast.success(before ? 'Account saved' : 'Account created', { description: saved.name });
      if (connectError)
        toast.error("Couldn't connect the provider", {
          description: `${connectError} Connect it from the account page.`,
        });
    },
  });
}

/** Archive or unarchive; the toast offers the reverse. */
export function useArchiveAccount() {
  const qc = useQueryClient();
  const m = useMutation({
    mutationFn: ({ account, archive }: { account: Account; archive: boolean }) =>
      archive ? archiveAccount(account.id) : unarchiveAccount(account.id),
    onSuccess: (_saved, { account, archive }) => {
      // Preferences leave out a default account while it is archived.
      refreshAccounts(qc, [keys.preferences]);
      toast.success(archive ? 'Account archived' : 'Account restored', {
        description: account.name,
        action: {
          label: 'Undo',
          onClick: () =>
            m.mutate({ account, archive: !archive }, { onError: fail("Couldn't undo") }),
        },
      });
    },
  });
  return m;
}

export function useDeleteAccount() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (account: Account) => deleteAccount(account.id),
    onSuccess: (_v, account) => {
      qc.removeQueries({ queryKey: keys.accounts.detail(account.id) });
      refreshAccounts(qc, [keys.bankProviders, keys.investmentProviders, keys.preferences]);
      toast.success('Account deleted', { description: account.name });
    },
  });
}

/** Investment accounts: set today's value; the server books the difference. */
export function useSetBalance(account: Account) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (balance: number) => updateAccountBalance(account.id, balance),
    onSuccess: () => {
      refreshAccounts(qc);
      toast.success('Value updated', { description: account.name });
    },
  });
}

/** Queue a bank sync reaching back `days` days (default 30) and open its review page. */
export function useSyncBank(account: Account, providerId: string | null) {
  const qc = useQueryClient();
  const navigate = useNavigate();
  return useMutation({
    mutationFn: (days: number = DEFAULT_SYNC_RANGE) => startSync(providerId ?? '', syncRange(days)),
    onSuccess: (res, days = DEFAULT_SYNC_RANGE) => {
      void qc.invalidateQueries({ queryKey: keys.jobs.all });
      toast.info('Bank sync started', {
        description: `Fetching ${account.name} from the bank, ${syncRangeLabel(days).toLowerCase()}.`,
      });
      void navigate(`/jobs/bank-sync/${res.job_id}`);
    },
    onError: fail(`Couldn't sync ${account.name}`),
  });
}

const POLL_MS = 2000;
const isRunning = (s: string | undefined) =>
  s === String(JobStatus.PENDING) || s === String(JobStatus.RUNNING);

/** Queue a portfolio sync and watch it until it finishes. */
export function useSyncPortfolio(account: Account) {
  const qc = useQueryClient();
  const navigate = useNavigate();
  const [jobId, setJobId] = useState<string | null>(null);
  const start = useMutation({
    mutationFn: () => startPortfolioSync({ account_id: account.id }),
    onSuccess: (res) => {
      setJobId(res.job_id);
      void qc.invalidateQueries({ queryKey: keys.jobs.all });
      toast.info('Portfolio sync started', {
        description: `Fetching ${account.name} from Trading 212.`,
      });
    },
    onError: fail(`Couldn't sync ${account.name}`),
  });
  const job = useQuery({
    queryKey: jobId ? keys.jobs.detail(jobId) : ['jobs', 'detail', 'none'],
    queryFn: () => getPortfolioSyncJob(jobId ?? ''),
    enabled: !!jobId,
    refetchInterval: (q) => (isRunning(q.state.data?.status) || !q.state.data ? POLL_MS : false),
  });
  const status = job.data?.status;
  // The job completes even when the account in it was refused or could not be read.
  const error = job.data?.error ?? portfolioDrift(job.data?.result, account.id)?.error;
  const handled = useRef<string | null>(null);
  useEffect(() => {
    if (!jobId || !status || isRunning(status) || handled.current === jobId) return;
    handled.current = jobId;
    refreshAccounts(qc, [keys.jobs.all]);
    if (status === String(JobStatus.COMPLETED) && !error) {
      toast.success('Portfolio synced', { description: `${account.name} is up to date.` });
    } else {
      const id = jobId;
      toast.error('Portfolio sync failed', {
        description: error ?? undefined,
        action: { label: 'View job', onClick: () => void navigate(`/jobs/portfolio-sync/${id}`) },
      });
    }
  }, [jobId, status, qc, account.name, error, navigate]);
  return {
    start: () => start.mutate(),
    syncing: start.isPending || (!!jobId && (isRunning(status) || !status)),
  };
}

/** Send the user to TrueLayer; they come back through /settings?bank_connected=true. */
export function useConnectBank() {
  return useMutation({
    mutationFn: (accountId: string) => getAuthUrl(accountId),
    onSuccess: ({ auth_url }, accountId) => {
      rememberBankConnect(accountId);
      window.location.assign(auth_url);
    },
    onError: fail("Couldn't start the bank connection"),
  });
}

export function useLinkBankAccount(providerId: string | null) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (externalId: string) => linkExternalAccount(providerId ?? '', externalId),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: keys.bankProviders });
      toast.success('Bank account linked', { description: 'You can sync it now.' });
    },
    onError: fail("Couldn't link the bank account"),
  });
}

export function useConnectBroker() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async ({ account, values }: { account: Account; values: BrokerFormValues }) => ({
      leaving: await connect(connectRequest(values, account.id)),
    }),
    onSuccess: ({ leaving }, { account, values }) => {
      if (leaving) return;
      refreshAccounts(qc, [keys.investmentProviders]);
      toast.success(`${BROKER_NAME[values.provider]} connected`, { description: account.name });
    },
  });
}

/** Read the units of a connected Zerodha account again, signing in first when needed. */
export function useUpdateUnits(account: Account) {
  const qc = useQueryClient();
  const update = useMutation({
    mutationFn: () => signInToZerodha({ account_id: account.id }),
    onSuccess: (leaving) => {
      if (leaving) return;
      refreshAccounts(qc, [keys.investmentProviders]);
      toast.success('Units updated', { description: account.name });
    },
    onError: (e) => {
      void qc.invalidateQueries({ queryKey: keys.investmentProviders });
      toastFailure("Couldn't update the units", e);
    },
  });
  return { start: () => update.mutate(), pending: update.isPending || update.data === true };
}

/** Disconnect whichever provider the account has. */
export function useDisconnect(account: Account) {
  const qc = useQueryClient();
  const investment = account.account_type === AccountType.INVESTMENT;
  return useMutation({
    mutationFn: (providerId: string) =>
      investment ? disconnectBroker(providerId) : disconnectBank(providerId),
    onSuccess: () => {
      // Only the list: the kept bank row is now inactive, so refetching its
      // balance (a child key) would just fail until it is reconnected.
      void qc.invalidateQueries({
        queryKey: investment ? keys.investmentProviders : keys.bankProviders,
        exact: !investment,
      });
      // Units that came from a provider can be changed by hand from now on.
      if (investment) void qc.invalidateQueries({ queryKey: keys.accounts.holdings(account.id) });
      toast.success('Provider disconnected', { description: account.name });
    },
  });
}
