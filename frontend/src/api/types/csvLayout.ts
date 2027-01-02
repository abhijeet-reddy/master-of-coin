/** Which column is which in a bank's CSV, as the user matched them (#445). */

/** How a date such as 03/04/2026 reads. */
export enum DateOrder {
  Dmy = 'dmy',
  Mdy = 'mdy',
  Ymd = 'ymd',
}

export enum Direction {
  In = 'in',
  Out = 'out',
}

/** Must match CsvLayout in backend/src/models/csv_layout.rs. Columns are counted from 0. */
export interface CsvLayout {
  /** The column names in order, in lower case with single spaces. */
  header: string[];
  columns: {
    date: number;
    /** Null while every date imported so far could be read one way only. */
    date_order: DateOrder | null;
    description: number;
    amounts:
      | {
          kind: 'one';
          column: number;
          /** What an amount with no minus is. */
          plain: Direction;
          /** The column that says debit or credit, when that decides instead. */
          direction_column: number | null;
        }
      | { kind: 'two'; money_out: number; money_in: number };
  };
}
