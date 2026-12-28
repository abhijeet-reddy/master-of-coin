import { SignDisplay, type Decimalish } from '@/lib/format';
import { usePreferences } from '@/lib/preferences';
import type { AccountCurrencies } from '@/lib/useAccountCurrencies';
import { Money } from './Money';
import { Skeleton } from './Skeleton';

export interface AccountMoneyProps {
  amount: Decimalish;
  accountId: string;
  currencies: AccountCurrencies;
  sign?: SignDisplay;
}

/**
 * A figure in its account's own currency. When that currency cannot be found the number is
 * shown without a symbol, never with the primary currency's.
 */
export function AccountMoney({ amount, accountId, currencies, sign }: AccountMoneyProps) {
  const { fmt } = usePreferences();
  const currency = currencies.currencyOf(accountId);
  if (currency) return <Money amount={amount} currency={currency} sign={sign} />;
  if (currencies.pending) return <Skeleton width={72} height={12} />;
  return <>{fmt.number(amount, { sign, minimumFractionDigits: 2, maximumFractionDigits: 2 })}</>;
}
