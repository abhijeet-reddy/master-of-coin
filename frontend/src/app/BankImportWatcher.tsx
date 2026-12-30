import { useEffect } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { useLocation, useNavigate } from 'react-router-dom';
import { toApiError } from '@/api/client';
import { keys } from '@/api/keys';
import { JobStatus } from '@/api/types';
import { invalidateAfterWrite } from '@/features/transactions/hooks/useTxMutations';
import {
  bankImportReport,
  importCounts,
  isFinished,
  untrackBankImport,
  useBankImportJob,
  useTrackedBankImports,
} from '@/lib/bankImportJobs';
import { toast } from '@/ui';

/**
 * Follows the bank imports started in this session, on whatever page the user is. When one
 * finishes it refreshes what an import changes and says how it went (#57). Mounted once.
 */
export function BankImportWatcher() {
  return useTrackedBankImports().map((id) => <Watch key={id} jobId={id} />);
}

function Watch({ jobId }: { jobId: string }) {
  const qc = useQueryClient();
  const navigate = useNavigate();
  const { pathname } = useLocation();
  const { data: job, error } = useBankImportJob(jobId);
  const gone = toApiError(error).status === 404;

  useEffect(() => {
    if (gone) untrackBankImport(jobId);
  }, [gone, jobId]);

  useEffect(() => {
    if (!job || !isFinished(job) || !untrackBankImport(jobId)) return;
    invalidateAfterWrite(qc);
    // The bank sync report re-checks which rows are imported.
    void qc.invalidateQueries({ queryKey: keys.jobs.all });

    const path = `/jobs/bank-import/${jobId}`;
    const action =
      pathname === path ? undefined : { label: 'Open job', onClick: () => void navigate(path) };
    const summary = bankImportReport(job)?.summary;
    if (job.status === JobStatus.FAILED)
      toast.error('Import stopped', {
        description: [summary ? `${importCounts(summary)}.` : '', job.error]
          .filter(Boolean)
          .join(' '),
        action,
      });
    else if (summary?.failed)
      toast.error('Some rows were not imported', {
        description: `${importCounts(summary)}.`,
        action,
      });
    else toast.success('Import complete', { description: `${importCounts(summary ?? {})}.` });
  }, [job, jobId, navigate, pathname, qc]);

  return null;
}
