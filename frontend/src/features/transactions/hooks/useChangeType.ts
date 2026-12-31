import { useFormContext } from 'react-hook-form';
import type { Transaction } from '@/api/types';
import { paymentTitle } from '../forms/paymentForm';
import type { TxFormValues } from '../forms/transactionForm';
import { usePeople } from './useTxQueries';

export type TxType = TxFormValues['kind'] | 'payment';

/**
 * Switch the form between expense, income and payment. A split and a payment both keep people
 * in `splits`, but they don't mean the same, so neither is carried over.
 */
export function useChangeType(tx?: Transaction) {
  const { getValues, setValue, formState } = useFormContext<TxFormValues>();
  const { data: people } = usePeople();
  const { defaultValues } = formState;

  return (type: TxType) => {
    const now = getValues();
    if (type !== 'payment' && !now.payment) return setValue('kind', type, { shouldDirty: true });
    if (type === 'payment' && now.payment) return;

    // What was saved with an expense or income is still there; anything else starts empty.
    const saved = tx && !tx.payment ? (defaultValues as TxFormValues) : undefined;
    const rows = saved?.splits ?? [];
    const toPayment = type === 'payment';
    setValue('payment', toPayment, { shouldDirty: true });
    setValue('payment_several', toPayment && rows.length > 0);
    setValue('payment_person_id', '');
    setValue('splits', rows);
    setValue('split_enabled', !toPayment && rows.length > 0);
    setValue('parts_enabled', !toPayment && !!saved?.parts_enabled);
    setValue('parts', toPayment ? [] : (saved?.parts ?? []));
    if (toPayment) {
      setValue('payer', 'self');
      // The money of a saved transaction keeps its direction.
      if (!tx) setValue('kind', 'income');
      return;
    }
    const name = people?.find((p) => p.id === now.payment_person_id)?.name;
    if (!tx && name && now.title === paymentTitle(now.kind, name)) setValue('title', '');
    setValue('kind', type);
  };
}
