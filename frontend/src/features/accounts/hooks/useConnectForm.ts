import { zodResolver } from '@hookform/resolvers/zod';
import { useForm } from 'react-hook-form';
import { toApiError } from '@/api/client';
import { CurrencyCode, InvestmentProviderType, type Account } from '@/api/types';
import { brokerDefaults, brokerSchema, type BrokerFormValues } from '../forms/accountForm';
import { zerodhaLinks } from '../lib/brokers';
import { useConnectBank, useConnectBroker } from './useAccountMutations';
import { useInvestmentProviders } from './useAccountQueries';

const checkBroker = zodResolver(brokerSchema);

/** Connect either kind: a bank through TrueLayer by redirect, a brokerage by API key or sign-in. */
export function useConnectForm(account: Account | undefined, onDone: () => void) {
  const bank = useConnectBank();
  const broker = useConnectBroker();
  const links = zerodhaLinks(useInvestmentProviders().data);
  const form = useForm<BrokerFormValues>({
    resolver: (values, context, options) => checkBroker({ ...values, links }, context, options),
    defaultValues: brokerDefaults(
      account?.currency === CurrencyCode.INR
        ? InvestmentProviderType.ZERODHA
        : InvestmentProviderType.TRADING_212
    ),
  });
  const submitBroker = form.handleSubmit(async (values) => {
    if (!account) return;
    try {
      const { leaving } = await broker.mutateAsync({ account, values });
      if (!leaving) onDone();
    } catch (err) {
      form.setError('root', { message: toApiError(err).message });
    }
  });
  return {
    form,
    submitBroker,
    connectBank: () => account && bank.mutate(account.id),
    pending:
      bank.isPending || broker.isPending || bank.isSuccess || (broker.data?.leaving ?? false),
  };
}
