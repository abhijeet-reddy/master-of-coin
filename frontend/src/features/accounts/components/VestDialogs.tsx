import { Plus, Trash2 } from 'lucide-react';
import { useState } from 'react';
import type { Account, DueVest, Holding, Vest } from '@/api/types';
import { DateStyle, toIsoDate } from '@/lib/format';
import { usePreferences } from '@/lib/preferences';
import {
  Button,
  ButtonVariant,
  ChoiceCards,
  DatePicker,
  EmptyState,
  Field,
  IconButton,
  Input,
  Select,
  type Choice,
} from '@/ui';
import {
  daysLater,
  nextRow,
  rowIsComplete,
  scheduleRequest,
  scheduleRows,
  sumUnits,
  vestAnswerErrors,
  vestAnswerRequest,
  VestChoice,
  type ScheduleRow,
  type VestAnswerValues,
} from '../forms/vestForm';
import { useAnswerVest, useSetSchedule } from '../hooks/useVests';
import { formatUnits } from '../lib/unitsModel';
import { FormDialog, useDialogForm, type DialogProps } from './dialogForm';
import units from './Units.module.css';
import styles from './Vests.module.css';

const CHOICES: Choice<VestChoice>[] = [
  { value: VestChoice.Received, label: 'I received units' },
  { value: VestChoice.NotYet, label: 'Not yet', hint: 'Keep them unvested and ask again.' },
  {
    value: VestChoice.NotVested,
    label: "Didn't vest",
    hint: 'Take them off the schedule. Nothing is added.',
  },
];

const SAVE: Record<VestChoice, string> = {
  [VestChoice.Received]: 'Add units',
  [VestChoice.NotYet]: 'Ask me later',
  [VestChoice.NotVested]: 'Remove from schedule',
};

const today = () => toIsoDate(new Date());

/** What happened on a vest day. Nothing is filled in: the figures are the user's to give. */
export function VestDialog({ vest, ...dialog }: DialogProps & { vest: DueVest }) {
  const { fmt } = usePreferences();
  const answer = useAnswerVest(vest);
  const currency = String(vest.currency);
  const f = useDialogForm<VestAnswerValues>({
    start: {
      choice: VestChoice.Received,
      units: '',
      cash: '',
      askAgainOn: daysLater(today(), 7),
    },
    check: (v) => vestAnswerErrors(v, vest.units, today()),
    save: async (v) => {
      await answer.mutateAsync(vestAnswerRequest(v));
      if (v.choice === VestChoice.Received)
        return `${formatUnits(v.units, fmt)} ${vest.symbol} added`;
      if (v.choice === VestChoice.NotYet)
        return `We'll ask again on ${fmt.date(v.askAgainOn, DateStyle.Medium)}`;
      return `${formatUnits(vest.units, fmt)} ${vest.symbol} removed from the schedule`;
    },
    onDone: () => dialog.onOpenChange(false),
  });
  const { v, errors } = f;
  const ready =
    v.choice === VestChoice.Received && !!v.units && !vestAnswerErrors(v, vest.units, '').units;
  return (
    <FormDialog
      {...dialog}
      title={`${formatUnits(vest.units, fmt)} ${vest.symbol} due ${fmt.date(vest.day, DateStyle.Medium)}`}
      description="Nothing is added to your balance until you confirm."
      save={SAVE[v.choice]}
      form={f}
    >
      <ChoiceCards
        label="What happened?"
        value={v.choice}
        options={CHOICES}
        onChange={(choice) => f.patch({ choice })}
      />
      {v.choice === VestChoice.Received ? (
        <>
          <Field
            label="Units you received"
            required
            error={errors.units}
            hint="After any that were kept or sold for tax. Your plan's statement shows this."
          >
            <Input
              numeric
              autoComplete="off"
              value={v.units}
              onChange={(e) => f.patch({ units: e.target.value })}
            />
          </Field>
          <Field
            label="Cash in the account now"
            error={errors.cash}
            hint={`The total, not an amount to add. Recorded: ${fmt.money(vest.cash, currency)}. Leave it blank to keep that.`}
          >
            <Input
              numeric
              autoComplete="off"
              leading={currency}
              value={v.cash}
              onChange={(e) => f.patch({ cash: e.target.value })}
            />
          </Field>
          <p className={units.sum} role="status">
            {ready
              ? `Adds ${formatUnits(v.units, fmt)} to your units and takes ${formatUnits(vest.units, fmt)} off unvested.`
              : ''}
          </p>
        </>
      ) : v.choice === VestChoice.NotYet ? (
        <Field label="Ask again on" required error={errors.askAgainOn}>
          <DatePicker
            required
            value={v.askAgainOn}
            onChange={(d) => d && f.patch({ askAgainOn: d })}
          />
        </Field>
      ) : null}
    </FormDialog>
  );
}

const GAPS = [
  { value: '1', label: 'Every month' },
  { value: '3', label: 'Every 3 months' },
  { value: '6', label: 'Every 6 months' },
  { value: '12', label: 'Every year' },
];

/** Every vest still to come for one stock. */
export function ScheduleDialog({
  account,
  holding,
  vests,
  ...dialog
}: DialogProps & { account: Account; holding: Holding; vests: Vest[] }) {
  const { fmt } = usePreferences();
  const set = useSetSchedule(account.id, holding.id);
  const [gap, setGap] = useState('3');
  const f = useDialogForm<{ rows: ScheduleRow[] }>({
    start: { rows: scheduleRows(vests) },
    check: (v) => (v.rows.every(rowIsComplete) ? {} : { rows: 'Enter the units for every date.' }),
    save: async (v) => {
      await set.mutateAsync(scheduleRequest(v.rows));
      return `${holding.symbol} schedule saved`;
    },
    onDone: () => dialog.onOpenChange(false),
  });
  const { rows } = f.v;
  const change = (key: string, p: Partial<ScheduleRow>) =>
    f.patch({ rows: rows.map((r) => (r.key === key ? { ...r, ...p } : r)) });
  return (
    <FormDialog
      {...dialog}
      title={`${holding.symbol} vesting schedule`}
      description="Units on this list are not in your balance or net worth."
      save="Save schedule"
      form={f}
    >
      {rows.length ? (
        <ul className={styles.rows}>
          {rows.map((r) => (
            <ScheduleRowFields
              key={r.key}
              row={r}
              invalid={!!f.errors.rows && !rowIsComplete(r)}
              onChange={(p) => change(r.key, p)}
              onRemove={() => f.patch({ rows: rows.filter((x) => x.key !== r.key) })}
            />
          ))}
        </ul>
      ) : (
        <EmptyState
          compact
          title="No dates yet"
          description="Add the first vest date. The next ones follow at the gap you pick."
        />
      )}
      {f.errors.rows ? (
        <p className={styles.rowsError} role="alert">
          {f.errors.rows}
        </p>
      ) : null}
      <div className={styles.addRow}>
        <Button
          icon={<Plus aria-hidden />}
          onClick={() => f.patch({ rows: [...rows, nextRow(rows, Number(gap), today())] })}
        >
          Add a date
        </Button>
        <Select
          aria-label="Gap to the next date"
          value={gap}
          onValueChange={setGap}
          options={GAPS}
        />
      </div>
      <p className={units.sum} role="status">
        {rows.length} {rows.length === 1 ? 'date' : 'dates'},{' '}
        {formatUnits(sumUnits(rows.map((r) => r.units)), fmt)} units in total
      </p>
    </FormDialog>
  );
}

function ScheduleRowFields({
  row,
  invalid,
  onChange,
  onRemove,
}: {
  row: ScheduleRow;
  invalid: boolean;
  onChange: (p: Partial<ScheduleRow>) => void;
  onRemove: () => void;
}) {
  const { fmt } = usePreferences();
  const day = fmt.date(row.day, DateStyle.Medium);
  return (
    <li>
      <DatePicker
        required
        aria-label={`Vest date, ${day}`}
        value={row.day}
        onChange={(d) => d && onChange({ day: d })}
      />
      <Input
        numeric
        autoComplete="off"
        placeholder="Units"
        aria-label={`Units on ${day}`}
        aria-invalid={invalid || undefined}
        value={row.units}
        onChange={(e) => onChange({ units: e.target.value })}
      />
      <IconButton
        label={`Remove ${day}`}
        icon={<Trash2 />}
        variant={ButtonVariant.Ghost}
        onClick={onRemove}
      />
      <Input
        autoComplete="off"
        maxLength={100}
        placeholder="Grant name (optional)"
        aria-label={`Grant for ${day}`}
        value={row.grant}
        onChange={(e) => onChange({ grant: e.target.value })}
      />
    </li>
  );
}
