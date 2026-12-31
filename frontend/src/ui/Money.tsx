import type { CSSProperties } from 'react';
import { usePreferences } from '@/lib/preferences';
import { Sign, SignDisplay, signOf, toNumber, type Decimalish } from '@/lib/format';
import { figurePair } from '@/lib/figurePair';
import { useShownCurrency } from '@/lib/useShownCurrency';
import { cx } from './cx';
import { ForeignMoney } from './ForeignMoney';
import { Skeleton } from './Skeleton';
import { Tooltip } from './Tooltip';
import { useCountUp } from './useCountUp';
import { MoneySize } from './types';
import styles from './Money.module.css';

export interface MoneyProps {
  amount: Decimalish;
  /** ISO code; defaults to the user's default currency. */
  currency?: string;
  /**
   * Auto (default): balances; negatives get a minus and the critical colour.
   * Always: flows; + in the positive colour, minus in ink.
   * Never: absolute value, no colour.
   */
  sign?: SignDisplay;
  /**
   * Converted equivalent shown under the native amount, e.g. `approx. €41.20`. Leave it out and
   * a figure in another currency shows its equivalent on hover instead. Pass null for neither,
   * when the equivalent is already printed next to the figure.
   *
   * With a currency picked in the header the two swap: the converted figure leads, and the
   * recorded one is underneath or on hover.
   */
  converted?: { amount: Decimalish; currency: string } | null;
  size?: MoneySize;
  className?: string;
}

function toneClass(sign: Sign, display: SignDisplay): string | undefined {
  if (display === SignDisplay.Never || sign === Sign.Zero) return undefined;
  if (sign === Sign.Pos) return display === SignDisplay.Always ? styles.pos : undefined;
  return display === SignDisplay.Auto ? styles.neg : undefined;
}

/** A money figure: tabular numerals, a real sign character, colour only as reinforcement. */
export function Money(props: MoneyProps) {
  const { prefs, display } = usePreferences();
  const { amount, currency = prefs.default_currency, converted } = props;
  if (!display || currency === prefs.default_currency) return <Figure {...props} />;
  if (converted === undefined) return <ShownMoney {...props} currency={currency} />;
  const { lead, second } = figurePair({ amount, currency }, converted, display);
  return <Figure {...props} {...lead} converted={second} word="from" />;
}

/** A figure recorded in another currency than the one picked in the header. */
function ShownMoney({ amount, currency, ...rest }: MoneyProps & { currency: string }) {
  const { fmt } = usePreferences();
  const shown = useShownCurrency(currency);
  if (shown.pending) return <Skeleton width={72} height={12} />;
  // Without a rate the recorded figure stays, and its hover says why.
  if (shown.missing) return <Figure amount={amount} currency={currency} {...rest} />;
  const from = `from ${fmt.money(amount, currency, { sign: rest.sign })} at ${shown.rate.toFixed(4)}`;
  return (
    <Tooltip content={from}>
      <span className={styles.foreign} data-shown-money>
        <Figure amount={toNumber(amount) * shown.rate} currency={shown.currency} {...rest} />
        <span className="sr-only">, {from}</span>
      </span>
    </Tooltip>
  );
}

function Figure({
  amount,
  currency,
  sign = SignDisplay.Auto,
  converted,
  size = MoneySize.Inline,
  className,
  word = 'approx.',
}: MoneyProps & { word?: string }) {
  const { fmt, prefs } = usePreferences();
  const code = currency ?? prefs.default_currency;
  const text = fmt.money(amount, code, { sign });
  // Headline figures count up; inline amounts in lists and tables stay still.
  const rolling = useCountUp(toNumber(amount), size !== MoneySize.Inline);
  const shown = rolling === null ? text : fmt.money(rolling, code, { sign });
  // Sized for the final text, so a hero figure keeps one size while it counts up to it.
  const fit =
    size === MoneySize.Hero
      ? ({ '--chars': Math.max(text.length, shown.length) } as CSSProperties)
      : undefined;
  const showEq = converted && converted.currency !== code;
  const classes = cx(styles.money, size !== MoneySize.Inline && styles[size], className);
  const body = (
    <>
      <data
        className={cx(styles.value, toneClass(signOf(amount), sign))}
        value={String(amount ?? '')}
        style={fit}
      >
        {shown}
      </data>
      {showEq ? (
        <span className={styles.eq}>
          {word} {fmt.money(converted.amount, converted.currency, { sign })}
        </span>
      ) : null}
    </>
  );
  const hint =
    converted === undefined && code !== prefs.default_currency && signOf(amount) !== Sign.Zero;
  return hint ? (
    <ForeignMoney figure={{ amount, currency: code, sign }} className={classes}>
      {body}
    </ForeignMoney>
  ) : (
    <span className={classes}>{body}</span>
  );
}
