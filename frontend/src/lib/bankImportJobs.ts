/**
 * Bank imports running in the background (#57).
 *
 * An import goes on after its dialog is closed, so the app remembers which ones this session
 * started. `BankImportWatcher` follows them on every page and says when they finish.
 */
import { useSyncExternalStore } from 'react';
import { useQuery } from '@tanstack/react-query';
import { toApiError } from '@/api/client';
import { getJob } from '@/api/jobs';
import { keys } from '@/api/keys';
import { JobStatus, type BackgroundJobDetail } from '@/api/types';
import type { BankImportReport, BankImportSummary } from '@/api/types/bankProvider';

const POLL_MS = 800;

let ids: readonly string[] = [];
const listeners = new Set<() => void>();

function set(next: readonly string[]) {
  ids = next;
  listeners.forEach((fn) => fn());
}

export function trackBankImport(jobId: string): void {
  if (!ids.includes(jobId)) set([...ids, jobId]);
}

/** Stop following an import. False when it was not followed, so its end is told only once. */
export function untrackBankImport(jobId: string): boolean {
  if (!ids.includes(jobId)) return false;
  set(ids.filter((id) => id !== jobId));
  return true;
}

export const useTrackedBankImports = () =>
  useSyncExternalStore(
    (fn) => {
      listeners.add(fn);
      return () => listeners.delete(fn);
    },
    () => ids
  );

export const isFinished = (job: BackgroundJobDetail | undefined): boolean =>
  job?.status === JobStatus.COMPLETED || job?.status === JobStatus.FAILED;

/** One import, read again until it is finished. A failed read is tried again too. */
export function useBankImportJob(jobId: string | null) {
  return useQuery({
    queryKey: keys.jobs.detail(jobId ?? ''),
    queryFn: () => getJob(jobId ?? ''),
    enabled: !!jobId,
    refetchInterval: (q) =>
      isFinished(q.state.data) || toApiError(q.state.error).status === 404 ? false : POLL_MS,
  });
}

/** What an import did so far. Null until the worker has started it. */
export const bankImportReport = (job: BackgroundJobDetail | undefined): BankImportReport | null =>
  (job?.result as BankImportReport | null | undefined) ?? null;

/** "12 imported, 3 linked, 1 skipped, 2 failed", leaving out what did not happen. */
export function importCounts(s: Partial<BankImportSummary>): string {
  return [
    `${s.created ?? 0} imported`,
    s.linked ? `${s.linked} linked` : '',
    s.skipped ? `${s.skipped} skipped` : '',
    s.failed ? `${s.failed} failed` : '',
  ]
    .filter(Boolean)
    .join(', ');
}

export const importProgress = (s: Pick<BankImportSummary, 'processed' | 'total'>): string =>
  `${s.processed} of ${s.total} ${s.total === 1 ? 'row' : 'rows'}`;
