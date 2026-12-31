import { useId, useState } from 'react';
import { CurrencyCode, InvestmentProviderType, type Account } from '@/api/types';
import { typeMeta } from '@/lib/accountTypes';
import { Button, ButtonVariant, Dialog, EmptyState, Field, Select, Skeleton } from '@/ui';
import {
  useAllAccounts,
  useBankProviders,
  useInvestmentProviders,
} from '../hooks/useAccountQueries';
import { useConnectForm } from '../hooks/useConnectForm';
import { BANK_PROVIDER_NAME, ProviderKind, providerState } from '../lib/accountsModel';
import { isBankType } from '@/lib/accountTypes';
import { BROKER_NAME } from '../lib/brokers';
import { isUnitAccount } from '../lib/unitsModel';
import { Notice } from './Notice';
import { NoticeKind } from './noticeKind';
import { ProviderFields } from './ProviderFields';
import styles from './Accounts.module.css';

interface Props {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  /** Preselected; without one the dialog asks which account. */
  account?: Account;
}

/** Accounts that can take a provider right now: bank or investment type, active, nothing connected. */
function useConnectable() {
  const accounts = useAllAccounts();
  const banks = useBankProviders();
  const investments = useInvestmentProviders();
  const ready = !!accounts.data && !!banks.data && !!investments.data;
  const list = ready
    ? accounts.data.filter((a) => providerState(a, banks.data, investments.data).connectable)
    : [];
  return { list, ready, error: accounts.error ?? banks.error ?? investments.error };
}

/** Connect a bank through TrueLayer, or an investment account to a provider. */
export function ConnectDialog({ open, onOpenChange, account }: Props) {
  const formId = useId();
  const connectable = useConnectable();
  const [pickedId, setPickedId] = useState<string | null>(account?.id ?? null);
  const picked = account ?? connectable.list.find((a) => a.id === pickedId);
  const c = useConnectForm(picked, () => onOpenChange(false));
  const kind = !picked
    ? ProviderKind.None
    : isBankType(picked.account_type)
      ? ProviderKind.Bank
      : ProviderKind.Investment;
  const errors = c.form.formState.errors;
  const broker = c.form.watch('provider');
  const zerodha = broker === InvestmentProviderType.ZERODHA;
  const wrongCurrency = zerodha && !!picked && picked.currency !== CurrencyCode.INR;
  const byUnits = !!picked && isUnitAccount(picked);

  const footer = (
    <>
      <Button onClick={() => onOpenChange(false)} disabled={c.pending}>
        Cancel
      </Button>
      {kind === ProviderKind.Bank ? (
        <Button variant={ButtonVariant.Primary} loading={c.pending} onClick={c.connectBank}>
          Continue to {BANK_PROVIDER_NAME}
        </Button>
      ) : null}
      {kind === ProviderKind.Investment ? (
        <Button
          type="submit"
          form={formId}
          variant={ButtonVariant.Primary}
          loading={c.pending}
          disabled={wrongCurrency}
        >
          {zerodha ? 'Continue to' : 'Connect'} {BROKER_NAME[broker]}
        </Button>
      ) : null}
    </>
  );

  return (
    <Dialog
      open={open}
      onOpenChange={(o) => !c.pending && onOpenChange(o)}
      title={picked ? `Connect ${picked.name}` : 'Connect provider'}
      description="Sync balances and transactions from your bank or brokerage."
      footer={footer}
    >
      <div className={styles.form}>
        {!account ? (
          <Field label="Account" required>
            {connectable.ready ? (
              <Select
                value={pickedId ?? undefined}
                onValueChange={setPickedId}
                placeholder={
                  connectable.list.length ? 'Pick an account' : 'No account can be connected'
                }
                disabled={!connectable.list.length}
                options={connectable.list.map((a) => ({
                  value: a.id,
                  label: `${a.name} (${typeMeta(a.account_type).label})`,
                }))}
              />
            ) : (
              <Skeleton height={36} />
            )}
          </Field>
        ) : null}
        {!account && connectable.ready && !connectable.list.length ? (
          <EmptyState
            compact
            title="Nothing to connect"
            description="Banks connect to checking, savings and credit card accounts; brokerages to investment accounts. Every one of those is connected already."
          />
        ) : null}
        {kind === ProviderKind.Bank ? (
          <Notice kind={NoticeKind.Info}>
            You will sign in with your bank on {BANK_PROVIDER_NAME}, then come back here to pick
            which bank account feeds {picked?.name}.
          </Notice>
        ) : null}
        {kind === ProviderKind.Investment ? (
          <form
            id={formId}
            className={styles.form}
            onSubmit={(e) => void c.submitBroker(e)}
            noValidate
          >
            <ProviderFields
              form={c.form}
              only={byUnits ? InvestmentProviderType.ZERODHA : undefined}
            />
            {wrongCurrency ? (
              <Notice kind={NoticeKind.Warn}>
                Zerodha holds everything in rupees, and {picked.name} is in {picked.currency}. Add a
                new account for Zerodha instead.
              </Notice>
            ) : byUnits ? (
              <Notice kind={NoticeKind.Warn}>
                The units and cash you entered are replaced by what Zerodha says you hold.
              </Notice>
            ) : null}
            {errors.root?.message ? <Notice reveal>{errors.root.message}</Notice> : null}
          </form>
        ) : null}
        {connectable.error && !account ? (
          <Notice>Couldn&apos;t load your accounts. Close and try again.</Notice>
        ) : null}
      </div>
    </Dialog>
  );
}
