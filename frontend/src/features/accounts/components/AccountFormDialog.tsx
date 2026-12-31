import { Controller } from 'react-hook-form';
import type { Account, AccountType } from '@/api/types';
import { CurrencyCode } from '@/api/types';
import { SELECTABLE_TYPES, typeMeta } from '@/lib/accountTypes';
import {
  Button,
  ButtonVariant,
  ChoiceCards,
  Dialog,
  Field,
  Input,
  Select,
  Textarea,
  type Choice,
} from '@/ui';
import { ValueChoice } from '../forms/accountForm';
import { useAccountForm } from '../hooks/useAccountForm';
import { HoldingFields, ValueLine } from './HoldingFields';
import { Notice } from './Notice';
import { NoticeKind } from './noticeKind';
import { ProviderFields } from './ProviderFields';
import styles from './Accounts.module.css';

const TYPE_OPTIONS = SELECTABLE_TYPES.map((t) => ({ value: t, label: typeMeta(t).label }));
const CURRENCY_OPTIONS = Object.values(CurrencyCode).map((c) => ({ value: c as string, label: c }));

const METHOD_OPTIONS: Choice<ValueChoice>[] = [
  {
    value: ValueChoice.Units,
    label: 'Units x market price',
    hint: 'Shares, funds or coins. Prices update every day.',
  },
  {
    value: ValueChoice.Synced,
    label: 'Sync from a provider',
    hint: 'The value comes from your brokerage.',
  },
  {
    value: ValueChoice.Manual,
    label: 'Entered by hand',
    hint: 'You update the value yourself.',
  },
];

interface Props {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  account?: Account;
  type?: AccountType;
}

/** The account modal, for create and edit. */
export function AccountFormDialog({ open, onOpenChange, account, type }: Props) {
  const f = useAccountForm(account, type, () => onOpenChange(false));
  const { formId } = f;
  const { control, register, formState } = f.form;
  const errors = formState.errors;
  return (
    <Dialog
      open={open}
      onOpenChange={(o) => !f.saving && onOpenChange(o)}
      title={f.creating ? 'Add account' : `Edit ${account?.name ?? 'account'}`}
      description={
        f.creating ? 'A place money lives: a bank account, a card, cash, a brokerage.' : undefined
      }
      footer={
        <>
          <Button onClick={() => onOpenChange(false)} disabled={f.saving}>
            Cancel
          </Button>
          <Button type="submit" form={formId} variant={ButtonVariant.Primary} loading={f.saving}>
            {f.zerodha
              ? 'Create and continue to Zerodha'
              : f.creating
                ? 'Create account'
                : 'Save changes'}
          </Button>
        </>
      }
    >
      <form id={formId} className={styles.form} onSubmit={(e) => void f.submit(e)} noValidate>
        <Field label="Name" required error={errors.name?.message}>
          <Input autoComplete="off" placeholder="e.g. Revolut Main" {...register('name')} />
        </Field>
        <div className={styles.two}>
          <Field label="Type" required error={errors.account_type?.message}>
            <Controller
              control={control}
              name="account_type"
              render={({ field }) => (
                <Select
                  value={field.value}
                  onValueChange={field.onChange}
                  options={TYPE_OPTIONS}
                  disabled={f.fixedType}
                />
              )}
            />
          </Field>
          <Field label="Currency" required error={errors.currency?.message}>
            <Controller
              control={control}
              name="currency"
              render={({ field }) => (
                <Select
                  value={f.zerodha ? CurrencyCode.INR : field.value}
                  onValueChange={field.onChange}
                  options={CURRENCY_OPTIONS}
                  disabled={f.fixedType || f.zerodha}
                />
              )}
            />
          </Field>
        </div>
        {f.fixedType ? (
          <Notice kind={NoticeKind.Info}>
            The type and currency can&apos;t change while the account is valued by its units.
          </Notice>
        ) : null}
        {f.picksMethod ? (
          <Controller
            control={control}
            name="method"
            render={({ field }) => (
              <ChoiceCards
                label="How is its value set?"
                value={field.value}
                options={METHOD_OPTIONS}
                onChange={field.onChange}
              />
            )}
          />
        ) : null}
        {f.byUnits ? (
          <div className={styles.section}>
            <HoldingFields cash draft={f.draft} />
            <ValueLine value={f.draft.value} currency={f.draft.currency} />
            <p className={styles.hint}>You can add more holdings after you create the account.</p>
          </div>
        ) : null}
        {f.syncing ? (
          <div className={styles.section}>
            <ProviderFields form={f.brokerForm} />
            {f.zerodha ? (
              <p className={styles.hint}>
                Zerodha holds everything in rupees, so the account is in INR.
              </p>
            ) : null}
          </div>
        ) : null}
        {f.creating && !f.byUnits && !f.syncing ? (
          <Field
            label="Opening balance"
            error={errors.initial_balance?.message}
            hint={f.liability ? 'Enter what you owe as a negative number.' : 'Blank means zero.'}
          >
            <Input
              numeric
              inputMode="decimal"
              placeholder="0.00"
              {...register('initial_balance')}
            />
          </Field>
        ) : null}
        <Field label="Notes" error={errors.notes?.message}>
          <Textarea rows={2} {...register('notes')} />
        </Field>
        {errors.root?.message ? <Notice reveal>{errors.root.message}</Notice> : null}
      </form>
    </Dialog>
  );
}
