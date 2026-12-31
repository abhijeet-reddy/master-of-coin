/** Job reads and writes. The detail polls while the job is queued or running. */
import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { useNavigate } from 'react-router-dom';
import { getSyncJob, getSyncMatches, retryBankImport, startSync } from '@/api/bankProviders';
import { syncRange, syncRangeDaysOf } from '@/lib/syncRange';
import { getBulkSyncJob, retryBulkSync, startBulkSync } from '@/api/bulkSync';
import { toApiError } from '@/api/client';
import { getDriftJob, retryDriftJob, setDriftIgnored } from '@/api/drift';
import { getPortfolioSyncJob, retryPortfolioSync } from '@/api/investmentProviders';
import { getJob, listJobs } from '@/api/jobs';
import { keys } from '@/api/keys';
import {
  JobType,
  JobStatus,
  type BackgroundJobDetail,
  type BulkSyncReport,
  type DriftReport,
  type PortfolioSyncReport,
  type PriceRefreshReport,
  type SyncItem,
} from '@/api/types';
import type { BankImportReport, BankSyncReport } from '@/api/types/bankProvider';
import { trackBankImport } from '@/lib/bankImportJobs';
import { toastFailure } from '@/lib/toastFailure';
import { toast } from '@/ui';
import type { DriftEntry } from '../lib/driftModel';
import { isJobActive, jobListParams, JOB_ROUTE } from '../lib/jobModel';

const POLL_MS = 2000;
const LIST_POLL_MS = 5000;

export function useJobs(page: number, jobType?: JobType) {
  const params = jobListParams(page, jobType);
  return useQuery({
    queryKey: keys.jobs.list(params),
    queryFn: () => listJobs(params),
    placeholderData: keepPreviousData,
    refetchInterval: (q) =>
      q.state.data?.some((j) => isJobActive(j.status)) ? LIST_POLL_MS : false,
  });
}

export function useJob(id: string) {
  return useQuery({
    queryKey: keys.jobs.detail(id),
    queryFn: () => getJob(id),
    enabled: !!id,
    refetchInterval: (q) => (isJobActive(q.state.data?.status) ? POLL_MS : false),
  });
}

export interface JobReports {
  [JobType.DRIFT_DETECTION]: DriftReport;
  [JobType.BULK_SYNC]: BulkSyncReport;
  [JobType.PORTFOLIO_SYNC]: PortfolioSyncReport;
  [JobType.BANK_SYNC]: BankSyncReport;
  [JobType.BANK_IMPORT]: BankImportReport;
  [JobType.PRICE_REFRESH]: PriceRefreshReport;
}

async function fetchReport(type: JobType, id: string): Promise<unknown> {
  switch (type) {
    case JobType.DRIFT_DETECTION:
      return (await getDriftJob(id)).result ?? null;
    case JobType.BULK_SYNC:
      return (await getBulkSyncJob(id)).result ?? null;
    case JobType.PORTFOLIO_SYNC:
      return (await getPortfolioSyncJob(id)).result ?? null;
    case JobType.BANK_SYNC:
      // The bank endpoint re-checks which rows are already imported on every read.
      return (await getSyncJob(id)).result ?? null;
    case JobType.BANK_IMPORT:
    case JobType.PRICE_REFRESH:
      return (await getJob(id)).result ?? null;
  }
}

export const jobReportKey = (type: JobType, id: string) =>
  [...keys.jobs.all, 'report', type, id] as const;

/** The parsed report of a finished job, from its type's endpoint. */
export function useJobReport<T extends JobType>(type: T, id: string, enabled: boolean) {
  return useQuery({
    queryKey: jobReportKey(type, id),
    queryFn: () => fetchReport(type, id) as Promise<JobReports[T] | null>,
    enabled: enabled && !!id,
  });
}

/**
 * Looks up which new bank rows the user may already have. Run each time the review opens, never
 * cached: transactions may have been added or deleted since the last look.
 */
export function useBankMatches(jobId: string) {
  return useMutation({
    mutationFn: async () => (await getSyncMatches(jobId)).matches,
    onError: (e) =>
      toast.error('Could not open the review', {
        description: `Checking for transactions you already have failed. ${toApiError(e).message}`,
      }),
  });
}

/**
 * Retry for the types that have it. Bank sync starts a fresh sync of the same connection; a bank
 * import sends the rows that did not go through, so there must be some.
 */
export function canRetry(
  type: JobType,
  job: Pick<BackgroundJobDetail, 'status' | 'input' | 'summary'>
) {
  if (type === JobType.BANK_SYNC) return typeof job.input?.bank_provider_id === 'string';
  // Prices are refreshed from the account, and by themselves every day.
  if (type === JobType.PRICE_REFRESH) return false;
  if (type === JobType.BANK_IMPORT) return job.status === JobStatus.FAILED || !!job.summary?.failed;
  return true;
}

export function useRetryJob(type: JobType) {
  const qc = useQueryClient();
  const navigate = useNavigate();
  return useMutation({
    mutationFn: async ({
      id,
      input,
    }: {
      id: string;
      input?: Record<string, unknown> | null;
    }): Promise<string> => {
      switch (type) {
        case JobType.DRIFT_DETECTION:
          return (await retryDriftJob(id)).job_id;
        case JobType.BULK_SYNC:
          return (await retryBulkSync(id)).job_id;
        case JobType.PORTFOLIO_SYNC:
          return (await retryPortfolioSync(id)).job_id;
        case JobType.BANK_IMPORT: {
          const { job_id } = await retryBankImport(id);
          trackBankImport(job_id);
          return job_id;
        }
        case JobType.BANK_SYNC: {
          const provider = input?.bank_provider_id;
          if (typeof provider !== 'string') throw new Error('This job has no bank connection.');
          // Reach back as far as the original sync did, ending now.
          return (await startSync(provider, syncRange(syncRangeDaysOf(input)))).job_id;
        }
        case JobType.PRICE_REFRESH:
          throw new Error('Refresh the prices from the account page.');
      }
    },
    onSuccess: (jobId) => {
      void qc.invalidateQueries({ queryKey: keys.jobs.all });
      toast.success('Job queued', { description: 'Opened the new job.' });
      void navigate(`/jobs/${JOB_ROUTE[type]}/${jobId}`);
    },
    onError: (e) => toastFailure('Could not retry', e),
  });
}

export function useStartBulkSync() {
  const qc = useQueryClient();
  const navigate = useNavigate();
  return useMutation({
    mutationFn: (items: SyncItem[]) => startBulkSync({ items }),
    onSuccess: (r) => {
      void qc.invalidateQueries({ queryKey: keys.jobs.all });
      toast.success('Sync started', {
        description: `${r.total_items} ${r.total_items === 1 ? 'item' : 'items'} queued.`,
      });
      void navigate(`/jobs/${JOB_ROUTE[JobType.BULK_SYNC]}/${r.job_id}`);
    },
  });
}

export interface IgnoreChange {
  entries: readonly DriftEntry[];
  ignored: boolean;
  /** This change takes back the last one, so it offers no Undo of its own. */
  undo?: boolean;
}

/** Ignore items of one drift report, or stop ignoring them. The toast offers Undo. */
export function useSetDriftIgnored(jobId: string) {
  const qc = useQueryClient();
  const change = useMutation({
    mutationFn: ({ entries, ignored }: IgnoreChange) =>
      setDriftIgnored(
        jobId,
        entries.map((e) => e.ref),
        ignored
      ),
    onSuccess: (job, { entries, ignored, undo }) => {
      qc.setQueryData(jobReportKey(JobType.DRIFT_DETECTION, jobId), job.result ?? null);
      // Other reports list the same items, and the history counts them.
      void qc.invalidateQueries({ queryKey: keys.jobs.all });
      void qc.invalidateQueries({ queryKey: keys.schedules.all });
      const what = entries.length === 1 ? entries[0].title : `${entries.length} items`;
      toast.success(ignored ? `Ignored: ${what}` : `No longer ignored: ${what}`, {
        description: ignored
          ? 'Left out of drift checks until an amount or a share changes.'
          : 'Back in this report and in the next drift checks.',
        action: undo
          ? undefined
          : {
              label: 'Undo',
              onClick: () => change.mutate({ entries, ignored: !ignored, undo: true }),
            },
      });
    },
    onError: (e, { ignored }) =>
      toastFailure(ignored ? 'Could not ignore' : 'Could not stop ignoring', e),
  });
  return change;
}
