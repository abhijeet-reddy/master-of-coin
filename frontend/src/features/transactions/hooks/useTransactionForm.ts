import { zodResolver } from '@hookform/resolvers/zod';
import { useEffect, useMemo } from 'react';
import { useForm, useFormState } from 'react-hook-form';
import { toApiError } from '@/api/client';
import { usePreferences } from '@/lib/preferences';
import {
  planSubmit,
  txFormDefaults,
  txFormSchema,
  TxFormMode,
  type TxFormSource,
  type TxFormValues,
} from '../forms/transactionForm';
import { useAccounts } from './useTxQueries';
import { useSaveTransaction } from './useTxMutations';

export type TxFormInput = Omit<TxFormSource, 'baseCurrency' | 'sourceCurrency'>;

const FIELDS = new Set(Object.keys(txFormSchema.shape));

/** Form state, defaults and submit for the create / edit / duplicate dialog. */
export function useTransactionForm(input: TxFormInput, onSaved: () => void) {
  const { prefs } = usePreferences();
  const accounts = useAccounts();
  const save = useSaveTransaction();
  const editing = input.mode === TxFormMode.Edit ? input.tx : undefined;
  const debtAccount = input.tx?.debt_metadata
    ? accounts.data?.find((a) => a.id === input.tx?.account_id)
    : undefined;

  const defaults = useMemo(
    () =>
      txFormDefaults({
        ...input,
        baseCurrency: prefs.default_currency,
        sourceCurrency: debtAccount ? String(debtAccount.currency) : undefined,
      }),
    // Defaults are read once per opening; the dialog is keyed per opening.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    []
  );

  const form = useForm<TxFormValues>({
    resolver: zodResolver(txFormSchema),
    defaultValues: defaults,
  });

  // A duplicated paid-by-others row keeps the payer's currency once accounts load.
  const debtCurrency = debtAccount ? String(debtAccount.currency) : null;
  useEffect(() => {
    if (debtCurrency && !form.getFieldState('payer_currency').isDirty)
      form.setValue('payer_currency', debtCurrency);
  }, [debtCurrency, form]);

  // ⛔ SUBSCRIBE to the dirty map. Do not read `form.formState.dirtyFields` at submit time.
  //
  // `formState` is a lazy Proxy: react-hook-form only maintains `dirtyFields` once
  // something READS it during render. Reading it inside the submit callback is too late —
  // the first read happens after the user has finished editing, so the map is `{}` on the
  // first submit of a dialog session and correct on the second. That is a money bug and it
  // presents as flaky: pick a group, Adjust shares, change a row to 90.00, save, and the
  // 90.00 is silently discarded because `splits` is omitted and the server re-derives
  // equal shares. 200 OK, no warning.
  //
  // `useFormState` performs that render-time read, so the map is actually computed. Keeping
  // the subscription in the SAME hook that submits is the point: if someone deletes this
  // call, `dirtyFields` below stops resolving and the build fails, rather than the signal
  // silently reverting to `{}`. The previous version was a comment asserting the map was
  // maintained; this is the subscription that makes it true.
  const { dirtyFields } = useFormState({ control: form.control, name: 'splits' });

  const submit = form.handleSubmit(async (values) => {
    try {
      // With a group set, `splits` is submitted only when the owner actually edited a
      // share, and that signal comes from the form rather than a hand-tracked flag.
      await save.mutateAsync(planSubmit(values, editing, dirtyFields));
      onSaved();
    } catch (err) {
      const e = toApiError(err);
      for (const [field, message] of Object.entries(e.fieldErrors)) {
        if (FIELDS.has(field)) form.setError(field as keyof TxFormValues, { message });
      }
      form.setError('root', { message: e.message });
    }
  });

  return { form, submit, saving: save.isPending, editing };
}
