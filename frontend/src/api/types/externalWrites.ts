/** What a request writes outside Master of Coin, as the server lists it (#114). */

export type ExternalWriteAction =
  | 'create'
  | 'update'
  | 'delete'
  | 'restore'
  | 'create_group'
  | 'connect'
  | 'fetch'
  | 'unknown';

export interface ExternalFieldChange {
  field: 'title' | 'total' | 'date' | 'group';
  /** Null when there is nothing before (a new expense) or after (a deleted one). */
  before: string | null;
  after: string | null;
}

/** What one person owes on the expense. A negative amount is owed to them. */
export interface PersonEffect {
  name: string;
  /** Null when the expense as it is now could not be read. */
  owes_before: string | null;
  owes_after: string;
  /** Null also when before and after are in different currencies. */
  change: string | null;
}

export interface ExternalWrite {
  action: ExternalWriteAction;
  /** One line saying what happens, shown as it is. */
  summary: string;
  transaction_id?: string;
  expense_url?: string;
  currency?: string;
  /** Set when the currency changes: the one the "before" amounts are in. */
  currency_before?: string;
  changes: ExternalFieldChange[];
  people: PersonEffect[];
  note?: string;
}

/** Body of a 428: nothing was saved, and `confirm_with` is the header value that goes ahead. */
export interface ConfirmationRequired {
  writes: ExternalWrite[];
  confirm_with: string;
}
