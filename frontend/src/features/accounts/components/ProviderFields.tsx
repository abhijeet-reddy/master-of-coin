import { Controller, type UseFormReturn } from 'react-hook-form';
import { InvestmentProviderType } from '@/api/types';
import { Field, Input, Select } from '@/ui';
import { ENV_OPTIONS, type BrokerFormValues } from '../forms/accountForm';
import { BROKER_OPTIONS } from '../lib/brokers';
import { BrokerScopeNotice } from './BrokerScopeNotice';
import { ZerodhaFields } from './ZerodhaFields';
import styles from './Accounts.module.css';

/**
 * Pick an investment provider, then what that provider needs: its key fields and what it can
 * sync. Another provider adds its own fields here and leaves the forms around it alone.
 */
export function ProviderFields({
  form,
  only,
}: {
  form: UseFormReturn<BrokerFormValues>;
  /** The one provider that fits the account, when there is no choice. */
  only?: InvestmentProviderType;
}) {
  const provider = form.watch('provider');
  return (
    <>
      <Field label="Provider" required>
        <Controller
          control={form.control}
          name="provider"
          render={({ field }) => (
            <Select
              value={field.value}
              onValueChange={field.onChange}
              options={BROKER_OPTIONS.filter((o) => !only || o.value === only)}
            />
          )}
        />
      </Field>
      {provider === InvestmentProviderType.TRADING_212 ? <Trading212Fields form={form} /> : null}
      {provider === InvestmentProviderType.ZERODHA ? <ZerodhaFields form={form} /> : null}
    </>
  );
}

function Trading212Fields({ form }: { form: UseFormReturn<BrokerFormValues> }) {
  const { errors } = form.formState;
  return (
    <>
      <BrokerScopeNotice />
      <p className={styles.hint}>
        Create an API key in Trading 212 under Settings, API. Read access to the portfolio is
        enough.
      </p>
      <div className={styles.two}>
        <Field label="API key" required error={errors.api_key?.message}>
          <Input type="password" autoComplete="off" {...form.register('api_key')} />
        </Field>
        <Field label="API secret" required error={errors.api_secret?.message}>
          <Input type="password" autoComplete="off" {...form.register('api_secret')} />
        </Field>
      </div>
      <Field label="Environment" required>
        <Controller
          control={form.control}
          name="environment"
          render={({ field }) => (
            <Select value={field.value} onValueChange={field.onChange} options={ENV_OPTIONS} />
          )}
        />
      </Field>
    </>
  );
}
