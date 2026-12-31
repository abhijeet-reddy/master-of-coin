import { Check, Copy } from 'lucide-react';
import { useState } from 'react';
import { Controller, type UseFormReturn } from 'react-hook-form';
import { zerodhaRedirectUrl } from '@/api/investmentProviders';
import { ZerodhaProduct } from '@/api/types';
import { Button, ButtonVariant, ChoiceCards, ControlSize, Field, Input, toast } from '@/ui';
import type { BrokerFormValues } from '../forms/accountForm';
import { useInvestmentProviders } from '../hooks/useAccountQueries';
import { zerodhaLinks } from '../lib/brokers';
import { Notice } from './Notice';
import { NoticeKind } from './noticeKind';
import acc from './Accounts.module.css';
import styles from './Zerodha.module.css';

const PRODUCT_OPTIONS = [
  { value: ZerodhaProduct.Kite, label: 'Kite', hint: 'Shares and ETFs' },
  { value: ZerodhaProduct.Coin, label: 'Coin', hint: 'Mutual funds' },
];

/** What Zerodha needs: the product, and once an API key. The sign-in itself is on its page. */
export function ZerodhaFields({ form }: { form: UseFormReturn<BrokerFormValues> }) {
  const { errors } = form.formState;
  const { hasKey } = zerodhaLinks(useInvestmentProviders().data);
  const [newKey, setNewKey] = useState(false);
  return (
    <>
      <Controller
        control={form.control}
        name="product"
        render={({ field }) => (
          <ChoiceCards
            label="What does this account hold?"
            value={field.value}
            options={PRODUCT_OPTIONS}
            onChange={field.onChange}
          />
        )}
      />
      {errors.product?.message ? <Notice reveal>{errors.product.message}</Notice> : null}
      <Notice kind={NoticeKind.Info}>
        You sign in on Zerodha&apos;s own page, and this app reads your units. It never places an
        order. Money you haven&apos;t invested is left out.
      </Notice>
      {hasKey && !newKey ? (
        <div className={styles.stored}>
          <p className={acc.hint}>The API key you entered before is used for this account too.</p>
          <Button
            size={ControlSize.Sm}
            variant={ButtonVariant.Ghost}
            onClick={() => setNewKey(true)}
          >
            Enter another key
          </Button>
        </div>
      ) : (
        <>
          <SetupSteps />
          <div className={acc.two}>
            <Field label="API key" required error={errors.api_key?.message}>
              <Input type="password" autoComplete="off" {...form.register('api_key')} />
            </Field>
            <Field label="API secret" required error={errors.api_secret?.message}>
              <Input type="password" autoComplete="off" {...form.register('api_secret')} />
            </Field>
          </div>
        </>
      )}
    </>
  );
}

function SetupSteps() {
  return (
    <ol className={styles.steps}>
      <li>
        Sign up at{' '}
        <a href="https://developers.kite.trade" target="_blank" rel="noreferrer">
          developers.kite.trade
        </a>{' '}
        and create an app of the free Personal type, with your Zerodha client ID.
      </li>
      <li>
        Enter this as its redirect URL:
        <RedirectUrl />
      </li>
      <li>Copy the app&apos;s API key and API secret into the fields below.</li>
    </ol>
  );
}

function RedirectUrl() {
  const url = zerodhaRedirectUrl();
  const [copied, setCopied] = useState(false);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(url);
      setCopied(true);
    } catch {
      toast.error("Couldn't copy the redirect URL", { description: 'Select it and copy it.' });
    }
  };
  return (
    <span className={styles.url}>
      <code>{url}</code>
      <Button
        size={ControlSize.Sm}
        icon={copied ? <Check aria-hidden /> : <Copy aria-hidden />}
        aria-label={copied ? 'Redirect URL copied' : 'Copy redirect URL'}
        onClick={() => void copy()}
      >
        {copied ? 'Copied' : 'Copy'}
      </Button>
    </span>
  );
}
