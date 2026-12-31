import { useId } from 'react';
import { FormProvider } from 'react-hook-form';
import type { Transaction } from '@/api/types';
import { DateStyle } from '@/lib/format';
import { usePreferences } from '@/lib/preferences';
import { Button, ButtonVariant, Dialog, Money, SignDisplay } from '@/ui';
import { TxFormMode } from '../../forms/transactionForm';
import { useTransactionForm } from '../../hooks/useTransactionForm';
import { useAccountsInUse } from '../../hooks/useTxQueries';
import { FormAlert } from '../FormAlert';
import { ChangedLinksDialog, FormLinks, SaveSummary } from '../links/FormLinks';
import { PaymentFields } from './PaymentFields';
import dialogs from './Dialogs.module.css';
import styles from './Payment.module.css';

interface Props {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  tx: Transaction;
}

/** Say that a transaction, an imported one for example, was a payment. Nothing is added. */
export function MarkAsPaymentDialog({ open, onOpenChange, tx }: Props) {
  const formId = useId();
  const { form, submit, saving, links, linksRef, ...rest } = useTransactionForm(
    { mode: TxFormMode.Edit, tx, asPayment: true },
    () => onOpenChange(false)
  );
  const { fmt, savedCurrency } = usePreferences();
  const account = useAccountsInUse([tx.account_id]).find((a) => a.id === tx.account_id);
  const currency = account ? String(account.currency) : savedCurrency;
  const into = Number(tx.amount) > 0;
  const error = form.formState.errors.root?.message;
  return (
    <Dialog
      open={open}
      onOpenChange={(o) => !saving && onOpenChange(o)}
      title="Mark as payment"
      description="Nothing is added to your account. This transaction stays, and stops counting as income or spending."
      footer={
        <>
          <SaveSummary parts={links.parts} onOpen={rest.showLinks} />
          <Button onClick={() => onOpenChange(false)} disabled={saving}>
            Cancel
          </Button>
          <Button type="submit" form={formId} variant={ButtonVariant.Primary} loading={saving}>
            Mark as payment
          </Button>
        </>
      }
    >
      <FormProvider {...form}>
        <form id={formId} className={dialogs.form} onSubmit={(e) => void submit(e)} noValidate>
          <div className={styles.source}>
            <span>
              <b>{tx.title}</b>
              <small>
                {fmt.date(tx.date, DateStyle.Medium)}
                {account ? `, ${into ? 'into' : 'out of'} ${account.name}` : ''}
              </small>
            </span>
            <Money amount={tx.amount} currency={currency} sign={SignDisplay.Always} />
          </div>
          <PaymentFields tx={tx} currency={currency} mark />
          <FormLinks links={links} currency={currency} innerRef={linksRef} />
          {error ? <FormAlert reveal>{error}</FormAlert> : null}
        </form>
        {links.changed.length ? (
          <ChangedLinksDialog
            changed={links.changed}
            parts={links.parts}
            currency={currency}
            onCancel={rest.dismissChanged}
            onSave={rest.confirmChanged}
          />
        ) : null}
      </FormProvider>
    </Dialog>
  );
}
