/** What the picked columns of a CSV give for the chosen account (#445). */
import { useMemo } from 'react';
import type { CurrencyCode } from '@/api/types';
import { allPicked, finishedRows, readCsv } from '../lib/csvColumns';
import type { CsvRows } from './useImport';
import type { CsvFile } from './useStatementFile';

export function useCsvReview(csv: CsvFile | undefined, currency: CurrencyCode | null) {
  return useMemo(() => {
    if (!csv) return null;
    const reading = readCsv(csv.table, csv.picks, currency);
    const rows = allPicked(csv.picks) ? finishedRows(reading) : null;
    const source: CsvRows | null =
      rows && currency
        ? { currency, rows, leftOut: reading.leftOut, oneWay: reading.oneWay }
        : null;
    return {
      ...csv,
      reading,
      /** What to review, once every question has an answer. */
      source,
      /** The columns have to be checked first. */
      unmatched: !csv.remembered || !(rows || reading.foreign),
    };
  }, [csv, currency]);
}

export type CsvReview = NonNullable<ReturnType<typeof useCsvReview>>;
