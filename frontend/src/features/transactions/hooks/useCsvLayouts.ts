/** The CSV columns the user has matched, kept on the server so every device knows them (#445). */
import { useMemo } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { keys } from '@/api/keys';
import { getCsvLayouts, saveCsvLayout } from '@/api/statementImport';
import type { CsvLayout } from '@/api/types';
import { toastFailure } from '@/lib/toastFailure';
import { findLayout, layoutOf, type ColumnPicks } from '../lib/csvColumns';
import type { CsvTable } from '../lib/csvTable';

export function useCsvLayouts() {
  const qc = useQueryClient();
  return useMemo(() => {
    const load = (): Promise<CsvLayout[]> =>
      // Without them the user is asked again, which is better than not reading the file.
      qc.fetchQuery({ queryKey: keys.csvLayouts, queryFn: getCsvLayouts }).catch(() => []);
    return {
      load,
      /** Keep these picks for the next file with the same columns. */
      remember: async (table: CsvTable, picks: ColumnPicks) => {
        const layout = layoutOf(table, picks);
        const known = findLayout(table, qc.getQueryData<CsvLayout[]>(keys.csvLayouts) ?? []);
        if (!layout || JSON.stringify(layout) === JSON.stringify(known)) return;
        try {
          await saveCsvLayout(layout);
          await qc.invalidateQueries({ queryKey: keys.csvLayouts });
        } catch (e) {
          toastFailure('The columns could not be remembered', e);
        }
      },
    };
  }, [qc]);
}
