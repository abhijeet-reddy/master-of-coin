import { Split } from 'lucide-react';
import { useEffect, useRef } from 'react';
import { FormProvider, useForm } from 'react-hook-form';
import type { ParsedTransaction } from '@/api/types';
import { Button, ButtonVariant, ControlSize, cx, Money, SignDisplay } from '@/ui';
import type { SplitFormValues } from '../../forms/splitForm';
import type { ImportApi } from '../../hooks/useImport';
import { usePeople } from '../../hooks/useTxQueries';
import {
  sharedTotal,
  splitProblem,
  splitSide,
  whoIn,
  type SplitDraft,
} from '../../lib/importSplits';
import { round2 } from '../../lib/ledger';
import { SplitFields } from './SplitFields';
import styles from './Dialogs.module.css';

interface RowProps {
  imp: ImportApi;
  row: ParsedTransaction;
  n: number;
}

/** Marks an import row as shared with other people, or paid back by them. */
export function SplitToggle({ imp, row, n, onOpen }: RowProps & { onOpen: () => void }) {
  const on = !!imp.state.splits[row.temp_id];
  return (
    <button
      type="button"
      className={styles.transferToggle}
      aria-label={`Split, row ${n}`}
      aria-pressed={on}
      disabled={!imp.state.selected.has(row.temp_id)}
      onClick={() => {
        imp.markSplit(row.temp_id, !on);
        if (!on) onOpen();
      }}
    >
      <Split aria-hidden />
      Split
    </button>
  );
}

interface PickerProps extends RowProps {
  currency: string;
  open: boolean;
  onToggle: () => void;
}

/** Who a row is split with, right under it. Opens to change it. */
export function SplitPicker({ imp, row, n, currency, open, onToggle }: PickerProps) {
  const ref = useRef<HTMLDivElement>(null);
  const draft = imp.state.splits[row.temp_id];

  // The list scrolls, so an editor opened on its last visible row would open out of sight.
  useEffect(() => {
    if (open) ref.current?.scrollIntoView({ block: 'nearest' });
  }, [open, draft.people.length]);

  return (
    <div ref={ref} className={styles.splitPanel} role="group" aria-label={`Split of row ${n}`}>
      <div className={styles.splitLine}>
        <SplitText draft={draft} amount={row.amount} currency={currency} />
        <Button
          size={ControlSize.Sm}
          variant={ButtonVariant.Ghost}
          aria-expanded={open}
          aria-label={open ? `Close the split of row ${n}` : `Change the split of row ${n}`}
          onClick={onToggle}
        >
          {open ? 'Close' : 'Change'}
        </Button>
      </div>
      {open ? <SplitEditor imp={imp} row={row} currency={currency} /> : null}
    </div>
  );
}

function SplitText({
  draft,
  amount,
  currency,
}: {
  draft: SplitDraft;
  amount: string;
  currency: string;
}) {
  const people = usePeople();
  const side = splitSide(amount);
  const problem = splitProblem(draft, amount);
  const picked = draft.people.flatMap(
    (p) => people.data?.find((x) => x.id === p.person_id)?.name ?? []
  );
  const shared = sharedTotal(draft);
  const rest = round2(Number(side.amount) - shared);
  const money = (n: number) => <Money amount={n} currency={currency} sign={SignDisplay.Never} />;
  const repaid = side.kind === 'income';
  return (
    <p className={styles.splitText}>
      <span>
        {picked.length === 0 ? (
          repaid ? (
            'Paid back by'
          ) : (
            'Split with'
          )
        ) : repaid ? (
          <>
            {whoIn(picked)} paid back {money(shared)}
            {rest > 0 ? <>, the other {money(rest)} is yours</> : null}
          </>
        ) : (
          <>
            {whoIn(picked)} {picked.length === 1 ? 'owes' : 'owe'} you {money(shared)}
            {rest >= 0 ? <>, your share is {money(rest)}</> : null}
          </>
        )}
      </span>
      {problem ? <span className={cx(styles.problem, styles.splitProblem)}>{problem}</span> : null}
    </p>
  );
}

/** The split fields of the transaction form, over one row of the review. */
function SplitEditor({ imp, row, currency }: Omit<RowProps, 'n'> & { currency: string }) {
  const id = row.temp_id;
  const draft = imp.state.splits[id];
  const { kind, amount } = splitSide(row.amount);
  const setSplit = imp.setSplit;
  const form = useForm<SplitFormValues>({
    defaultValues: { kind, amount, split_group_id: draft.groupId, splits: [...draft.people] },
  });

  useEffect(() => {
    form.setValue('kind', kind);
    form.setValue('amount', amount);
  }, [form, kind, amount]);

  // The review keeps the split, because rows outlive their editor.
  useEffect(() => {
    const { unsubscribe } = form.watch((v) =>
      setSplit(id, {
        groupId: v.split_group_id ?? '',
        people: (v.splits ?? []).map((p) => ({
          person_id: p?.person_id ?? '',
          amount: p?.amount ?? '',
        })),
      })
    );
    return unsubscribe;
  }, [form, id, setSplit]);

  return (
    <FormProvider {...form}>
      <SplitFields
        currency={currency}
        row={{ shareMode: draft.mode, onShareMode: (mode) => setSplit(id, { mode }) }}
      />
    </FormProvider>
  );
}
