import { ArrowLeftRight } from 'lucide-react';
import { useCallback, useEffect, useMemo, useRef } from 'react';
import type { ParsedTransaction } from '@/api/types';
import type { CounterpartDraft } from '../../forms/transferForm';
import type { ImportApi } from '../../hooks/useImport';
import { useCategories } from '../../hooks/useTxQueries';
import { takenCounterparts } from '../../lib/importModel';
import { transferCategoryId } from '../../lib/options';
import { CounterpartFields } from './CounterpartFields';
import styles from './Dialogs.module.css';

interface Props {
  imp: ImportApi;
  row: ParsedTransaction;
  n: number;
}

/** Marks an import row as money moved between the user's own accounts. */
export function TransferToggle({ imp, row, n }: Props) {
  const { data: categories } = useCategories();
  const on = !!imp.state.transfers[row.temp_id];
  return (
    <button
      type="button"
      className={styles.transferToggle}
      aria-label={`Transfer, row ${n}`}
      aria-pressed={on}
      disabled={!imp.state.selected.has(row.temp_id)}
      onClick={() => imp.markTransfer(row.temp_id, !on, transferCategoryId(categories))}
    >
      <ArrowLeftRight aria-hidden />
      Transfer
    </button>
  );
}

/** Asks for the other side of a transfer row, right under it. */
export function TransferPicker({ imp, row, n }: Props) {
  const ref = useRef<HTMLDivElement>(null);
  const { selected, transfers, accountId } = imp.state;
  const draft = transfers[row.temp_id];
  const taken = useMemo(
    () => takenCounterparts(imp.rows, selected, transfers),
    [imp.rows, selected, transfers]
  );
  const setCounterpart = imp.setCounterpart;
  const onChange = useCallback(
    (patch: Partial<CounterpartDraft>) => setCounterpart(row.temp_id, patch),
    [setCounterpart, row.temp_id]
  );

  // The list scrolls, so a panel opened on its last visible row would open out of sight.
  useEffect(() => {
    ref.current?.scrollIntoView({ block: 'nearest' });
  }, [draft.accountId, draft.nothingToLink, draft.createNew, draft.different]);

  return (
    <div
      ref={ref}
      className={styles.transferPanel}
      role="group"
      aria-label={`Other side of the transfer, row ${n}`}
    >
      <CounterpartFields
        tx={{ amount: row.amount, date: row.date }}
        ownAccountId={accountId}
        value={draft}
        onChange={onChange}
        taken={taken}
        amountRequired
      />
    </div>
  );
}
