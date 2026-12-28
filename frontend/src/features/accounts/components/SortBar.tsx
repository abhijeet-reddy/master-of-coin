import { Field, Select } from '@/ui';
import { ACCOUNT_SORTS, type AccountSort } from '../lib/accountsModel';
import styles from './Accounts.module.css';

const SORT_LABEL: Record<AccountSort, string> = {
  balance: 'Largest balance',
  created: 'Newest first',
  name: 'Name',
};

export interface SortBarProps {
  sort: AccountSort;
  onSort: (sort: AccountSort) => void;
  /** The base currency when balances in several currencies are compared, else null. */
  convertedTo: string | null;
}

/** Orders the accounts inside each type group. */
export function SortBar({ sort, onSort, convertedTo }: SortBarProps) {
  return (
    <div className={styles.sortBar}>
      {sort === 'balance' && convertedTo ? (
        <p className={styles.note}>Balances compared in {convertedTo}</p>
      ) : null}
      <div className={styles.sort}>
        <Field label="Sort" plain>
          <Select
            value={sort}
            onValueChange={onSort}
            options={ACCOUNT_SORTS.map((s) => ({ value: s, label: SORT_LABEL[s] }))}
          />
        </Field>
      </div>
    </div>
  );
}
