import { usePreferences } from '@/lib/preferences';
import type { SignDisplay } from '@/lib/format';
import { Money } from './Money';
import { MoneySize } from './types';
import styles from './TotalFigure.module.css';

export interface TotalFigureProps {
  amount: number;
  /** ISO code; defaults to the user's default currency. */
  currency?: string;
  sign?: SignDisplay;
}

/**
 * A money figure for a `<StatGroup fit>`. It holds the room of its final text, so its cell keeps
 * still while the figure counts up.
 */
export function TotalFigure({ amount, currency, sign }: TotalFigureProps) {
  const { fmt, prefs } = usePreferences();
  const code = currency ?? prefs.default_currency;
  return (
    <span className={styles.total} data-final={fmt.money(amount, code, { sign })}>
      <Money amount={amount} currency={code} sign={sign} size={MoneySize.Medium} />
    </span>
  );
}
