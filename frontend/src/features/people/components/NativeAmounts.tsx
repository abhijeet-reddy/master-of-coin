import { usePreferences } from '@/lib/preferences';
import type { DebtBalance, NativeAmount } from '@/lib/debtCurrency';
import { DEBT_LABEL, DebtDirection } from '../lib/peopleModel';
import styles from './People.module.css';

/**
 * The debt in the currencies it was made in, under a converted figure. Renders nothing when
 * everything is already in the default currency. The amounts carry no sign, so when some run
 * the other way each direction gets its own line that says which it is.
 */
export function NativeAmounts({ balance }: { balance: DebtBalance }) {
  const { fmt } = usePreferences();
  if (!balance.foreign) return null;
  const sum = (natives: readonly NativeAmount[]) =>
    natives.map((n) => fmt.money(Math.abs(n.amount), n.currency)).join(' + ');
  const owesMe = balance.natives.filter((n) => n.amount > 0);
  const iOwe = balance.natives.filter((n) => n.amount < 0);
  return (
    <span className={styles.natives}>
      {owesMe.length && iOwe.length ? (
        <>
          <span>
            {DEBT_LABEL[DebtDirection.OwesMe]} {sum(owesMe)}
          </span>
          <span>
            {DEBT_LABEL[DebtDirection.IOwe]} {sum(iOwe)}
          </span>
        </>
      ) : (
        <span>{sum(balance.natives)}</span>
      )}
      {balance.missing.length ? (
        <span className={styles.missing}>No rate for {balance.missing.join(', ')}</span>
      ) : null}
    </span>
  );
}
