import { useId, type ReactNode } from 'react';
import { useForm, useWatch } from 'react-hook-form';
import { toApiError } from '@/api/client';
import {
  HoldingChangeKind,
  ValueMethod,
  type Account,
  type AccountHoldings,
  type Holding,
} from '@/api/types';
import { DateStyle, toIsoDate, toNumber } from '@/lib/format';
import { usePreferences } from '@/lib/preferences';
import {
  Button,
  ButtonVariant,
  ChoiceCards,
  ConfirmDialog,
  DatePicker,
  Dialog,
  Field,
  Input,
  Switch,
  toast,
} from '@/ui';
import { focusFirstInvalid } from '../forms/focusFirstInvalid';
import {
  CASH_ERROR,
  emptyHolding,
  holdingErrors,
  holdingRequest,
  isCash,
  isPositiveUnits,
  isUnits,
  PRICE_ERROR,
  startUnitsRequest,
  UNITS_ERROR,
  type HoldingErrors,
  type HoldingValues,
} from '../forms/holdingForm';
import {
  useAddHolding,
  useChangeHolding,
  useRemoveHolding,
  useSetPrice,
  useStartUnits,
  useStopUnits,
} from '../hooks/useHoldings';
import { formatUnits, unitsAfter } from '../lib/unitsModel';
import { HoldingFields, ValueLine } from './HoldingFields';
import { Notice } from './Notice';
import styles from './Accounts.module.css';
import units from './Units.module.css';

export interface DialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

/**
 * One small form in a dialog. `check` names the fields that can't be saved; `save` throws when
 * the server refuses, and its message is shown above the buttons.
 */
function useDialogForm<V extends object>(options: {
  start: V;
  check: (v: V) => Partial<Record<keyof V, string>>;
  save: (v: V) => Promise<string>;
  onDone: () => void;
}) {
  const id = useId();
  const form = useForm<{ v: V; tried: boolean; refused: string | null }>({
    defaultValues: { v: options.start, tried: false, refused: null } as never,
  });
  const state = useWatch({ control: form.control }) as {
    v: V;
    tried: boolean;
    refused: string | null;
  };
  const set = form.setValue as (name: string, value: unknown) => void;
  const submit = form.handleSubmit(async () => {
    const v = form.getValues('v' as never) as V;
    set('refused', null);
    set('tried', true);
    if (Object.values(options.check(v)).some(Boolean)) {
      focusFirstInvalid(id);
      return;
    }
    try {
      toast.success(await options.save(v));
      options.onDone();
    } catch (e) {
      const error = toApiError(e);
      if (!error.isDeclined) set('refused', error.message);
    }
  });
  return {
    id,
    v: state.v,
    errors: (state.tried ? options.check(state.v) : {}) as Partial<Record<keyof V, string>>,
    refused: state.refused,
    saving: form.formState.isSubmitting,
    /** Merges into what is there now, so a late answer can't undo typing. */
    patch: (p: Partial<V>) => {
      set('refused', null);
      set('v', { ...(form.getValues('v' as never) as V), ...p });
    },
    submit,
  };
}

function FormDialog({
  open,
  onOpenChange,
  title,
  description,
  save,
  form,
  children,
}: DialogProps & {
  title: string;
  description?: string;
  save: string;
  form: Pick<ReturnType<typeof useDialogForm>, 'id' | 'saving' | 'refused' | 'submit'>;
  children: ReactNode;
}) {
  return (
    <Dialog
      open={open}
      onOpenChange={(o) => !form.saving && onOpenChange(o)}
      title={title}
      description={description}
      footer={
        <>
          <Button onClick={() => onOpenChange(false)} disabled={form.saving}>
            Cancel
          </Button>
          <Button
            type="submit"
            form={form.id}
            variant={ButtonVariant.Primary}
            loading={form.saving}
          >
            {save}
          </Button>
        </>
      }
    >
      <form id={form.id} className={styles.form} noValidate onSubmit={(e) => void form.submit(e)}>
        {children}
        {form.refused ? <Notice reveal>{form.refused}</Notice> : null}
      </form>
    </Dialog>
  );
}

const today = () => toIsoDate(new Date());

function DayField({ value, onChange }: { value: string; onChange: (day: string) => void }) {
  return (
    <Field label="Date" required>
      <DatePicker required value={value} onChange={(d) => d && onChange(d)} />
    </Field>
  );
}

/** Whether the money went through this account's cash, and how much it was. */
function CashSide({
  sold,
  currency,
  value,
  error,
  onChange,
}: {
  sold: boolean;
  currency: string;
  value: { on: boolean; amount: string };
  error?: string;
  onChange: (v: { on: boolean; amount: string }) => void;
}) {
  return (
    <>
      <Switch
        checked={value.on}
        onCheckedChange={(on) => onChange({ ...value, on })}
        label={sold ? "Add the money to this account's cash" : "Pay from this account's cash"}
        description="Leave it off if the money went through another account."
      />
      {value.on ? (
        <Field label={sold ? 'Money received' : 'Money paid'} required error={error}>
          <Input
            numeric
            autoComplete="off"
            leading={currency}
            placeholder="0.00"
            value={value.amount}
            onChange={(e) => onChange({ ...value, amount: e.target.value })}
          />
        </Field>
      ) : null}
    </>
  );
}

/** Switch an account that is entered by hand to units x market price. */
export function StartUnitsDialog({ account, ...dialog }: DialogProps & { account: Account }) {
  const start = useStartUnits(account);
  const currency = String(account.currency);
  const f = useDialogForm<HoldingValues>({
    start: emptyHolding,
    check: holdingErrors,
    save: async (v) => {
      await start.mutateAsync(startUnitsRequest(v));
      return `${account.name} now follows the market price`;
    },
    onDone: () => dialog.onOpenChange(false),
  });
  return (
    <FormDialog
      {...dialog}
      title="Value by units"
      description="From today the balance is your units at the market price, plus cash. Earlier history stays as it is."
      save="Use units"
      form={f}
    >
      <HoldingFields cash draft={{ value: f.v, errors: f.errors, patch: f.patch, currency }} />
      <ValueLine value={f.v} currency={currency} />
    </FormDialog>
  );
}

interface AddValues extends HoldingValues {
  day: string;
  paid: { on: boolean; amount: string };
}

export function AddHoldingDialog({ account, ...dialog }: DialogProps & { account: Account }) {
  const add = useAddHolding(account.id);
  const currency = String(account.currency);
  const f = useDialogForm<AddValues>({
    start: { ...emptyHolding, day: today(), paid: { on: false, amount: '' } },
    check: (v): HoldingErrors & { paid?: string } => ({
      ...holdingErrors(v),
      paid: v.paid.on && !isCash(v.paid.amount) ? CASH_ERROR : undefined,
    }),
    save: async (v) => {
      const holding = holdingRequest(v);
      if (!holding) throw new Error('Nothing picked');
      const cash = v.paid.on ? { cash: v.paid.amount.trim() } : {};
      await add.mutateAsync({ ...holding, day: v.day, ...cash });
      return `${holding.symbol} added`;
    },
    onDone: () => dialog.onOpenChange(false),
  });
  return (
    <FormDialog {...dialog} title="Add a holding" save="Add holding" form={f}>
      <HoldingFields draft={{ value: f.v, errors: f.errors, patch: f.patch, currency }} />
      <DayField value={f.v.day} onChange={(day) => f.patch({ day })} />
      <CashSide
        sold={false}
        currency={currency}
        value={f.v.paid}
        error={f.errors.paid}
        onChange={(paid) => f.patch({ paid })}
      />
      <ValueLine value={f.v} currency={currency} />
    </FormDialog>
  );
}

type Move = HoldingChangeKind.Buy | HoldingChangeKind.Sell | HoldingChangeKind.Correction;
const MOVES: { value: Move; label: string }[] = [
  { value: HoldingChangeKind.Buy, label: 'Bought or received' },
  { value: HoldingChangeKind.Sell, label: 'Sold or moved out' },
  { value: HoldingChangeKind.Correction, label: 'Correct the total' },
];

interface MoveValues {
  kind: Move;
  units: string;
  day: string;
  cash: { on: boolean; amount: string };
}

export function ChangeUnitsDialog({
  account,
  holding,
  ...dialog
}: DialogProps & { account: Account; holding: Holding }) {
  const { fmt } = usePreferences();
  const change = useChangeHolding(account.id);
  const f = useDialogForm<MoveValues>({
    start: {
      kind: HoldingChangeKind.Buy,
      units: '',
      day: today(),
      cash: { on: false, amount: '' },
    },
    check: (v) => ({
      // Whether enough was held on that day is the server's to say.
      units: (v.kind === HoldingChangeKind.Correction ? isUnits : isPositiveUnits)(v.units)
        ? undefined
        : UNITS_ERROR,
      cash:
        v.kind !== HoldingChangeKind.Correction && v.cash.on && !isCash(v.cash.amount)
          ? CASH_ERROR
          : undefined,
    }),
    save: async ({ kind, units: typed, day, cash }) => {
      const move = { holding_id: holding.id, units: typed.trim(), day };
      const now = await change.mutateAsync(
        kind === HoldingChangeKind.Correction
          ? { ...move, kind }
          : { ...move, kind, ...(cash.on ? { cash: cash.amount.trim() } : {}) }
      );
      const held = now.holdings.find((h) => h.id === holding.id)?.units ?? '0';
      return `${holding.symbol}: you now hold ${formatUnits(held, fmt)}`;
    },
    onDone: () => dialog.onOpenChange(false),
  });
  const { kind, day } = f.v;
  const correcting = kind === HoldingChangeKind.Correction;
  const isToday = day === today();
  const after = isUnits(f.v.units) ? unitsAfter(kind, holding.units, f.v.units) : null;
  return (
    <FormDialog {...dialog} title={`Change ${holding.symbol} units`} save="Save" form={f}>
      <ChoiceCards<Move>
        label="What changed?"
        value={kind}
        options={MOVES}
        onChange={(next) => f.patch({ kind: next })}
      />
      <div className={styles.two}>
        <Field label={correcting ? 'Units you held' : 'Units'} required error={f.errors.units}>
          <Input
            numeric
            autoComplete="off"
            value={f.v.units}
            onChange={(e) => f.patch({ units: e.target.value })}
          />
        </Field>
        <DayField value={day} onChange={(d) => f.patch({ day: d })} />
      </div>
      {correcting ? null : (
        <CashSide
          sold={kind === HoldingChangeKind.Sell}
          currency={String(account.currency)}
          value={f.v.cash}
          error={f.errors.cash}
          onChange={(cash) => f.patch({ cash })}
        />
      )}
      <p className={units.sum} role="status">
        {after === null || after < 0
          ? `You hold ${formatUnits(holding.units, fmt)}.`
          : correcting && !isToday
            ? `${fmt.date(day, DateStyle.Medium)}: ${formatUnits(after, fmt)} units. Later changes still count.`
            : `You hold ${formatUnits(holding.units, fmt)}, and ${formatUnits(after, fmt)} after this.`}
      </p>
    </FormDialog>
  );
}

export function PriceDialog({
  account,
  holding,
  ...dialog
}: DialogProps & { account: Account; holding: Holding }) {
  const set = useSetPrice(account.id, holding.id);
  const f = useDialogForm<{ price: string }>({
    start: { price: '' },
    check: (v) => ({ price: isPositiveUnits(v.price) ? undefined : PRICE_ERROR }),
    save: async (v) => {
      await set.mutateAsync(v.price.trim());
      return `Price of ${holding.symbol} updated`;
    },
    onDone: () => dialog.onOpenChange(false),
  });
  return (
    <FormDialog
      {...dialog}
      title={`Type a price for ${holding.symbol}`}
      description="Used until a newer market price arrives."
      save="Use this price"
      form={f}
    >
      <Field label="Price of one unit" required error={f.errors.price}>
        <Input
          numeric
          autoComplete="off"
          leading={holding.price_currency}
          value={f.v.price}
          onChange={(e) => f.patch({ price: e.target.value })}
        />
      </Field>
    </FormDialog>
  );
}

export function CashDialog({
  account,
  cash,
  ...dialog
}: DialogProps & { account: Account; cash: string }) {
  const { fmt } = usePreferences();
  const change = useChangeHolding(account.id);
  const currency = String(account.currency);
  const f = useDialogForm<{ cash: string; day: string }>({
    start: { cash: '', day: today() },
    check: (v) => ({ cash: isCash(v.cash) ? undefined : CASH_ERROR }),
    save: async (v) => {
      await change.mutateAsync({ kind: HoldingChangeKind.Cash, cash: v.cash.trim(), day: v.day });
      return 'Cash updated';
    },
    onDone: () => dialog.onOpenChange(false),
  });
  return (
    <FormDialog
      {...dialog}
      title="Correct cash"
      description="The new total, not an amount to add. It doesn't count as income or spending."
      save="Save"
      form={f}
    >
      <div className={styles.two}>
        <Field
          label="Cash in the account"
          required
          error={f.errors.cash}
          hint={`Recorded now: ${fmt.money(cash, currency)}`}
        >
          <Input
            numeric
            autoComplete="off"
            leading={currency}
            value={f.v.cash}
            onChange={(e) => f.patch({ cash: e.target.value })}
          />
        </Field>
        <DayField value={f.v.day} onChange={(day) => f.patch({ day })} />
      </div>
    </FormDialog>
  );
}

export function RemoveHoldingDialog({
  account,
  holding,
  ...dialog
}: DialogProps & { account: Account; holding: Holding }) {
  const remove = useRemoveHolding(account.id);
  return (
    <ConfirmDialog
      {...dialog}
      title={`Remove ${holding.symbol}?`}
      confirmLabel="Remove"
      onConfirm={() => remove.mutateAsync(holding.id)}
    >
      For a holding added by mistake. Its units and all its changes go, and so does its part of the
      value history. If you sold it, use Change units instead.
    </ConfirmDialog>
  );
}

export function StopUnitsDialog({
  account,
  holdings,
  ...dialog
}: DialogProps & { account: Account; holdings: AccountHoldings }) {
  const { fmt } = usePreferences();
  const stop = useStopUnits(account);
  const total = toNumber(holdings.total);
  return (
    <ConfirmDialog
      {...dialog}
      title="Enter the value by hand?"
      confirmLabel="Enter by hand"
      destructive={false}
      onConfirm={() =>
        stop.mutateAsync(undefined).then((now) => {
          if (now.method === ValueMethod.Ledger)
            toast.success(`${account.name} is now entered by hand`);
        })
      }
    >
      The value stays at {fmt.money(total, String(account.currency))} until you update it or connect
      a provider. The history stays. To go back to units, you enter them again.
    </ConfirmDialog>
  );
}
