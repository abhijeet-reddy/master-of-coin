import { zodResolver } from '@hookform/resolvers/zod';
import { useId } from 'react';
import { useForm, useWatch, type UseFormReturn } from 'react-hook-form';
import { toApiError } from '@/api/client';
import { AccountType, type Account } from '@/api/types';
import { usePreferences } from '@/lib/preferences';
import {
  accountDefaults,
  accountSchema,
  followsZerodha,
  ValueChoice,
  type AccountFormValues,
  type BrokerFormValues,
} from '../forms/accountForm';
import { focusFirstInvalid } from '../forms/focusFirstInvalid';
import type { HoldingErrors, HoldingValues } from '../forms/holdingForm';
import { zerodhaLinks } from '../lib/brokers';
import { isUnitAccount } from '../lib/unitsModel';
import { useSaveAccount } from './useAccountMutations';
import { useInvestmentProviders } from './useAccountQueries';

const checkAccount = zodResolver(accountSchema);

/** Create or edit an account; on create an investment account also says how its value is set. */
export function useAccountForm(
  account: Account | undefined,
  type: AccountType | undefined,
  onSaved: () => void
) {
  const { prefs } = usePreferences();
  const formId = useId();
  const save = useSaveAccount(account);
  const links = zerodhaLinks(useInvestmentProviders().data);
  const form = useForm<AccountFormValues>({
    resolver: (values, context, options) => checkAccount({ ...values, links }, context, options),
    defaultValues: accountDefaults(account, prefs.default_currency, type),
  });
  const [accountType, method, holding, currency, provider] = useWatch({
    control: form.control,
    name: ['account_type', 'method', 'holding', 'currency', 'provider'],
  });
  const submit = form.handleSubmit(
    async (values) => {
      try {
        const { leaving } = await save.mutateAsync(values);
        if (!leaving) onSaved();
      } catch (err) {
        form.setError('root', { message: toApiError(err).message });
      }
    },
    () => focusFirstInvalid(formId)
  );
  const creating = !account;
  const investment = creating && accountType === AccountType.INVESTMENT;
  const held = form.formState.errors.holding as
    | Partial<Record<keyof HoldingErrors, { message?: string }>>
    | undefined;
  return {
    formId,
    form,
    /** The same form, seen as the provider fields it contains. */
    brokerForm: form as unknown as UseFormReturn<BrokerFormValues>,
    /** What the new account holds, when it is valued by units. */
    draft: {
      value: holding,
      currency,
      errors: Object.fromEntries(
        Object.entries(held ?? {}).map(([field, e]) => [field, e?.message])
      ) as HoldingErrors,
      patch: (p: Partial<HoldingValues>) =>
        form.setValue(
          'holding',
          { ...form.getValues('holding'), ...p },
          { shouldValidate: form.formState.isSubmitted }
        ),
    },
    submit,
    saving: save.isPending || (save.data?.leaving ?? false),
    creating,
    /** A new investment account picks how its value is set. */
    picksMethod: investment,
    byUnits: investment && method === ValueChoice.Units,
    syncing: investment && method === ValueChoice.Synced,
    /** Its account is in INR whatever was picked. */
    zerodha: creating && followsZerodha({ account_type: accountType, method, provider }),
    /** Its cash and holdings are in this currency, and only investments have holdings. */
    fixedType: !!account && isUnitAccount(account),
    liability: accountType === AccountType.CREDIT_CARD || accountType === AccountType.DEBT,
  };
}
