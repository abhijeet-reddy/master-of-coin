import type { ReactNode } from 'react';
import type { Decimalish, SignDisplay } from '@/lib/format';
import { usePrimaryEquivalent } from '@/lib/usePrimaryEquivalent';
import { cx } from './cx';
import { Tooltip } from './Tooltip';
import styles from './Money.module.css';

interface ForeignMoneyProps {
  figure: { amount: Decimalish; currency: string; sign: SignDisplay };
  className: string;
  children: ReactNode;
}

/**
 * Wraps a figure that is not in the primary currency: hovering it shows the primary-currency
 * equivalent, and screen readers get the same words after the figure.
 */
export function ForeignMoney({ figure, className, children }: ForeignMoneyProps) {
  const { amount, currency, sign } = figure;
  const { text, missing, base } = usePrimaryEquivalent(amount, currency, sign);
  const tip =
    text ?? (missing ? `No ${currency} to ${base} rate available` : 'Loading exchange rate');
  return (
    <Tooltip content={tip}>
      <span className={cx(className, styles.foreign)} data-foreign-money>
        {children}
        {text ? <span className="sr-only">, {text}</span> : null}
      </span>
    </Tooltip>
  );
}
