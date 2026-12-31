import { useId, type ComponentProps, type RefObject } from 'react';
import { Controller, FormProvider, useFormContext, useWatch } from 'react-hook-form';
import type { Transaction } from '@/api/types';
import { usePreferences } from '@/lib/preferences';
import {
  Button,
  ButtonVariant,
  Combobox,
  DatePicker,
  Dialog,
  Field,
  Input,
  Select,
  Switch,
  Textarea,
} from '@/ui';
import {
  effectiveAmount,
  hasParticipants,
  TxFormMode,
  type TxFormValues,
} from '../../forms/transactionForm';
import { blankPart } from '../../forms/partsForm';
import { useChangeType, type TxType } from '../../hooks/useChangeType';
import { useTransactionForm, type TxFormInput } from '../../hooks/useTransactionForm';
import { useAccountsInUse, useCategories, usePeople } from '../../hooks/useTxQueries';
import { accountOptions, categoryOptions, currencyOptions, personOptions } from '../../lib/options';
import { AlertKind } from '../alertKind';
import { FormAlert } from '../FormAlert';
import { Segmented } from '../Segmented';
import type { FormLinks as Links } from '../../hooks/useFormLinks';
import { ChangedLinksDialog, FormLinks, SaveSummary } from '../links/FormLinks';
import { ParticipantFields } from './ParticipantFields';
import { PartFields } from './PartFields';
import { PaymentDirection, PaymentFields } from './PaymentFields';
import { SplitFields } from './SplitFields';
import styles from './Dialogs.module.css';

interface Props {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  source: TxFormInput;
}

const TITLES: Record<TxFormMode, [string, string]> = {
  [TxFormMode.Create]: ['Add transaction', 'Add transaction'],
  [TxFormMode.Edit]: ['Edit transaction', 'Save changes'],
  [TxFormMode.Duplicate]: ['Duplicate transaction', 'Add copy'],
};

const TYPES = [
  { value: 'expense', label: 'Expense' },
  { value: 'income', label: 'Income' },
  { value: 'payment', label: 'Payment' },
] as const;
const PAYERS = [
  { value: 'self', label: 'I paid' },
  { value: 'other', label: 'Someone else' },
] as const;

export function TransactionFormDialog({ open, onOpenChange, source }: Props) {
  const formId = useId();
  const { form, submit, saving, editing, links, linksRef, ...tx } = useTransactionForm(source, () =>
    onOpenChange(false)
  );
  const [title, action] = TITLES[source.mode];
  return (
    <Dialog
      open={open}
      onOpenChange={(o) => !saving && onOpenChange(o)}
      title={title}
      footer={
        <>
          <SaveSummary parts={links.parts} onOpen={tx.showLinks} />
          <Button onClick={() => onOpenChange(false)} disabled={saving}>
            Cancel
          </Button>
          <Button type="submit" form={formId} variant={ButtonVariant.Primary} loading={saving}>
            {action}
          </Button>
        </>
      }
    >
      <FormProvider {...form}>
        <form id={formId} className={styles.form} onSubmit={(e) => void submit(e)} noValidate>
          <TransactionFields tx={editing} links={links} linksRef={linksRef} />
          {form.formState.errors.root?.message ? (
            <FormAlert reveal>{form.formState.errors.root.message}</FormAlert>
          ) : null}
        </form>
        {links.changed.length ? (
          <ChangedLinks links={links} onCancel={tx.dismissChanged} onSave={tx.confirmChanged} />
        ) : null}
      </FormProvider>
    </Dialog>
  );
}

function ChangedLinks(props: {
  links: Links;
  onCancel: () => void;
  onSave: ComponentProps<typeof ChangedLinksDialog>['onSave'];
}) {
  const { links, ...rest } = props;
  return (
    <ChangedLinksDialog
      changed={links.changed}
      parts={links.parts}
      currency={useFormCurrency()}
      {...rest}
    />
  );
}

/** The currency the amount is in: the account's, or the picked one when someone else paid. */
function useFormCurrency(tx?: Transaction): string {
  const { prefs } = usePreferences();
  const accounts = useAccountsInUse(tx ? [tx.account_id] : []);
  const { control } = useFormContext<TxFormValues>();
  const [payer, payerCurrency, accountId] = useWatch({
    control,
    name: ['payer', 'payer_currency', 'account_id'],
  });
  if (payer === 'other') return payerCurrency;
  const account = accounts.find((a) => a.id === accountId);
  return account ? String(account.currency) : prefs.default_currency;
}

/** `tx` is the transaction being edited; a new one or a copy has none. */
function TransactionFields({
  tx,
  links,
  linksRef,
}: {
  tx?: Transaction;
  links: Links;
  linksRef: RefObject<HTMLDivElement | null>;
}) {
  const editing = !!tx;
  const accounts = useAccountsInUse(tx ? [tx.account_id] : []);
  const categories = useCategories();
  const people = usePeople();
  const { control, register, formState, getValues, setValue } = useFormContext<TxFormValues>();
  const values = useWatch({ control }) as TxFormValues;
  const errors = formState.errors;
  const divided = values.parts_enabled;

  /** The category moves into the first part, and back when there are no parts any more. */
  const divide = (on: boolean) => {
    const { parts, category_id } = getValues();
    if (on && parts.length === 0) setValue('parts', [blankPart(category_id), blankPart()]);
    if (!on && !category_id) setValue('category_id', parts[0]?.category_id ?? '');
    setValue('parts_enabled', on, { shouldDirty: true });
  };
  const other = values.payer === 'other';
  const participants = hasParticipants(values, editing);
  const currency = useFormCurrency(tx);
  const changeType = useChangeType(tx);
  const accountLabel = !values.payment
    ? 'Account'
    : values.kind === 'income'
      ? 'Into account'
      : 'From account';
  const accountField = (
    <Field label={accountLabel} required error={errors.account_id?.message}>
      <Controller
        control={control}
        name="account_id"
        render={({ field }) => (
          <Combobox
            value={field.value || null}
            onChange={(v) => field.onChange(v ?? '')}
            options={accountOptions(accounts, { excludeDebt: true })}
            placeholder="Pick an account"
            searchPlaceholder="Search accounts"
          />
        )}
      />
    </Field>
  );
  const titleField = (
    <Field label="Title" required error={errors.title?.message}>
      <Input
        autoComplete="off"
        placeholder={values.payment ? 'e.g. Payment from Arya' : 'e.g. Groceries'}
        {...register('title')}
      />
    </Field>
  );

  return (
    <>
      <div className={styles.two}>
        <Controller
          control={control}
          name="kind"
          render={({ field }) => (
            <Segmented<TxType>
              legend="Type"
              value={values.payment ? 'payment' : field.value}
              options={tx?.debt_metadata || tx?.transfer_info ? TYPES.slice(0, 2) : TYPES}
              onChange={changeType}
            />
          )}
        />
        {values.payment ? (
          <PaymentDirection />
        ) : (
          <Controller
            control={control}
            name="payer"
            render={({ field }) => (
              <Segmented
                legend="Who paid?"
                value={field.value}
                options={PAYERS}
                onChange={field.onChange}
                disabled={editing}
              />
            )}
          />
        )}
      </div>

      {values.payment ? (
        <PaymentFields tx={tx} currency={currency} account={accountField} />
      ) : (
        <>
          {other ? (
            <>
              <div className={styles.two}>
                <Field label="Paid by" required error={errors.payer_person_id?.message}>
                  <Controller
                    control={control}
                    name="payer_person_id"
                    render={({ field }) => (
                      <Combobox
                        value={field.value || null}
                        onChange={(v) => field.onChange(v ?? '')}
                        options={personOptions(people.data)}
                        placeholder="Pick a person"
                        searchPlaceholder="Search people"
                        disabled={editing}
                      />
                    )}
                  />
                </Field>
                <Field label="Currency" required>
                  <Controller
                    control={control}
                    name="payer_currency"
                    render={({ field }) => (
                      <Select
                        value={field.value}
                        onValueChange={field.onChange}
                        options={currencyOptions}
                        disabled={editing}
                      />
                    )}
                  />
                </Field>
              </div>
              <FormAlert kind={AlertKind.Info}>
                This won&apos;t affect any account balance. A debt will be tracked.
              </FormAlert>
            </>
          ) : (
            accountField
          )}

          {titleField}

          <div className={styles.two}>
            <Field
              label="Amount"
              required
              error={errors.amount?.message}
              hint={participants ? 'Amount is auto-calculated from your share below.' : undefined}
            >
              <Input
                numeric
                inputMode="decimal"
                leading={currency}
                readOnly={participants}
                {...register('amount')}
              />
            </Field>
            <Field label="Category" error={errors.category_id?.message}>
              <Controller
                control={control}
                name="category_id"
                render={({ field }) => (
                  <Combobox
                    value={divided ? null : field.value || null}
                    onChange={(v) => field.onChange(v ?? '')}
                    options={categoryOptions(categories.data)}
                    placeholder={divided ? 'Divided below' : 'Uncategorised'}
                    searchPlaceholder="Search categories"
                    clearable
                    disabled={divided}
                  />
                )}
              />
            </Field>
          </div>

          {tx?.transfer_info ? null : (
            <Switch checked={divided} onCheckedChange={divide} label="Divide between categories" />
          )}
          {divided ? (
            <PartFields total={effectiveAmount(values, editing)} currency={currency} />
          ) : null}
        </>
      )}
      {values.payment ? titleField : null}

      <div className={styles.two}>
        <Field label="Date" required error={errors.date?.message}>
          <Controller
            control={control}
            name="date"
            render={({ field }) => (
              <DatePicker
                value={field.value || null}
                onChange={(v) => field.onChange(v ?? '')}
                required
              />
            )}
          />
        </Field>
        <Field label="Time" required error={errors.time?.message} hint="Your local time">
          <Input type="time" {...register('time')} />
        </Field>
      </div>

      <Field label="Notes" error={errors.notes?.message} revealError>
        <Textarea rows={2} {...register('notes')} />
      </Field>

      {values.payment ? null : (
        <>
          {!other ? (
            <Controller
              control={control}
              name="split_enabled"
              render={({ field }) => (
                <Switch
                  checked={field.value}
                  onCheckedChange={field.onChange}
                  label="Split with others"
                />
              )}
            />
          ) : null}
          {!other && values.split_enabled ? <SplitFields currency={currency} /> : null}
        </>
      )}
      {participants ? <ParticipantFields currency={currency} /> : null}
      <FormLinks links={links} currency={currency} innerRef={linksRef} />
    </>
  );
}
