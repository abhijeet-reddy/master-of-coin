import { zodResolver } from '@hookform/resolvers/zod';
import { useEffect, useMemo, useRef, useState } from 'react';
import { useForm } from 'react-hook-form';
import { toApiError } from '@/api/client';
import { usePreferences } from '@/lib/preferences';
import {
  planMark,
  planSubmit,
  txFormDefaults,
  txFormSchema,
  TxFormMode,
  type TxFormSource,
  type TxFormValues,
} from '../forms/transactionForm';
import { spendingAccounts } from '../lib/options';
import { useAccounts } from './useTxQueries';
import { useSaveTransaction } from './useTxMutations';
import { useFormLinks } from './useFormLinks';
import type { LinkPicks } from '../lib/linkChoices';

export type TxFormInput = Omit<TxFormSource, 'baseCurrency' | 'copyAccountId'>;

const FIELDS = new Set(Object.keys(txFormSchema.shape));

export const CREATE_TIMEOUT_MESSAGE =
  'The server took too long to respond, so this may already be saved. Saving again without changes won’t add it twice.';

/** Form state, defaults and submit for the create / edit / duplicate dialog. */
export function useTransactionForm(input: TxFormInput, onSaved: () => void) {
  const { prefs } = usePreferences();
  const accounts = useAccounts();
  const save = useSaveTransaction();
  const editing = input.mode === TxFormMode.Edit ? input.tx : undefined;
  // The account the form would start on, and whether the picker still offers it (#254): a
  // copy's source account, or the default account of the default currency for a new one (#42).
  let wanted: string | undefined;
  if (input.mode === TxFormMode.Duplicate) {
    wanted = input.tx?.debt_metadata ? undefined : input.tx?.account_id;
  } else if (input.mode === TxFormMode.Create && !input.defaultAccountId) {
    wanted = prefs.default_accounts[prefs.default_currency];
  }
  const startAccountId = spendingAccounts(accounts.data).find((a) => a.id === wanted)?.id;

  const defaults = useMemo(
    () =>
      txFormDefaults({
        ...input,
        defaultAccountId: input.defaultAccountId ?? startAccountId,
        baseCurrency: prefs.default_currency,
        copyAccountId: startAccountId,
      }),
    // Defaults are read once per opening; the dialog is keyed per opening.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    []
  );

  const form = useForm<TxFormValues>({
    resolver: zodResolver(txFormSchema),
    defaultValues: defaults,
  });
  // The first field registered is the first to get the focus, and a payment starts with who.
  form.register('payment_person_id');

  // Accounts can load or change after the form opens: fill in the wanted account once it
  // is known to be offered, and drop it if it no longer is. A picked account is left alone.
  useEffect(() => {
    if (!wanted) return;
    const current = form.getValues('account_id');
    if (startAccountId && !current) {
      form.setValue('account_id', startAccountId);
      form.clearErrors('account_id');
    } else if (!startAccountId && current === wanted) {
      form.setValue('account_id', '');
    }
  }, [wanted, startAccountId, form]);

  const { links, settle, ask, accept, dismiss } = useFormLinks(form, editing);
  const linksRef = useRef<HTMLDivElement>(null);
  const showLinks = () => {
    linksRef.current?.scrollIntoView({ block: 'nearest' });
    // The first option, or "Check again" when there is none.
    linksRef.current?.querySelector<HTMLElement>('input, button')?.focus();
  };
  // Looking for matches can take a moment, and a second click must not save twice.
  const [checking, setChecking] = useState(false);

  const saveWith = async (values: TxFormValues, picked: LinkPicks) => {
    setChecking(true);
    const choices = await settle(values, picked).finally(() => setChecking(false));
    if (!choices) return showLinks();
    try {
      // `splits` is always sent: the frontend owns the arithmetic and the backend
      // validates it. No dirty-map subscription, because there is nothing to infer.
      const plan =
        input.asPayment && editing ? planMark(values, editing) : planSubmit(values, editing);
      if (choices.length) plan.body.split_links = choices;
      await save.mutateAsync(plan);
      onSaved();
    } catch (err) {
      const e = toApiError(err);
      if (e.isDeclined) return;
      if (e.changedLinks.length) return ask(e.changedLinks);
      for (const [field, message] of Object.entries(e.fieldErrors)) {
        if (FIELDS.has(field)) form.setError(field as keyof TxFormValues, { message });
      }
      // A create that timed out may already be saved. Re-saving the same values
      // reuses its idempotency key, so say so instead of a bare "Try again" (#124).
      const message = e.outcomeUnknown && !editing ? CREATE_TIMEOUT_MESSAGE : e.message;
      form.setError('root', { message });
    }
  };
  const submitWith = (picked: LinkPicks) => form.handleSubmit((values) => saveWith(values, picked));

  return {
    form,
    submit: submitWith({}),
    saving: save.isPending || checking,
    editing,
    links,
    linksRef,
    showLinks,
    /** Save with what was picked after a provider had changed. */
    confirmChanged: (choices: Parameters<typeof accept>[0]) => void submitWith(accept(choices))(),
    dismissChanged: dismiss,
  };
}
