import { ChevronDown, Coins } from 'lucide-react';
import { CurrencyCode } from '@/api/types/currency';
import { useDisplayCurrency } from '@/lib/displayCurrency';
import { usePreferences } from '@/lib/preferences';
import { Menu, MenuLabel, MenuRadioGroup } from '@/ui';
import { useCurrencyChoice } from './useCurrencyChoice';
import styles from './CurrencySwitch.module.css';

/** Every amount in the currency it was recorded in. */
const ORIGINAL = 'ORIGINAL';

const names = new Intl.DisplayNames('en', { type: 'currency' });
const CURRENCIES = Object.values(CurrencyCode).map((c) => ({
  value: c as string,
  label: c,
  hint: names.of(c),
}));

/** Header menu: show every amount in one currency, or each as it was recorded (#21). */
export function CurrencySwitch() {
  const { savedCurrency } = usePreferences();
  const display = useDisplayCurrency();
  const { choose, loading } = useCurrencyChoice();
  const options = [
    { value: ORIGINAL, label: 'Original', hint: `Totals in ${savedCurrency}` },
    ...CURRENCIES,
  ];
  const now = display ? names.of(display) : 'original currencies';
  return (
    <>
      <Menu
        label="Show amounts in"
        trigger={
          <button
            type="button"
            className={styles.trigger}
            data-on={display ? true : undefined}
            aria-label={`Show amounts in: ${now}`}
            aria-busy={loading}
          >
            <span className={styles.k} aria-hidden>
              Show in
            </span>
            <span className={styles.v} aria-hidden>
              {display ? null : <Coins className={styles.coins} />}
              <span key={display ?? ORIGINAL} className={styles.code}>
                {display ?? 'Original'}
              </span>
              <ChevronDown className={styles.chevron} />
            </span>
          </button>
        }
      >
        <MenuLabel>Show amounts in</MenuLabel>
        <MenuRadioGroup
          value={display ?? ORIGINAL}
          onValueChange={(v) => void choose(v === ORIGINAL ? null : (v as CurrencyCode))}
          options={options}
        />
      </Menu>
      <span className="sr-only" role="status">
        {display ? `Amounts shown in ${now}` : ''}
      </span>
    </>
  );
}
