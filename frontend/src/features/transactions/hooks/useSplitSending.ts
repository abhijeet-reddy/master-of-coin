import { useQueryClient } from '@tanstack/react-query';
import { useEffect } from 'react';
import { isFinished, useBankImportJob } from '@/lib/bankImportJobs';
import { invalidateAfterWrite } from './useTxMutations';

/** Follows the job that sends the splits of a file import, and refreshes their sync tags. */
export function useSplitSending(jobId: string) {
  const qc = useQueryClient();
  const { data: job } = useBankImportJob(jobId);
  const finished = isFinished(job);
  useEffect(() => {
    if (finished) invalidateAfterWrite(qc);
  }, [finished, qc]);
  const summary = (job?.result?.summary ?? {}) as { succeeded?: number; failed?: number };
  return { job, sent: summary.succeeded ?? 0, failed: summary.failed ?? 0 };
}
