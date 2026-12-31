import type { Budget } from '@/api/types';
import { toNumber, type Decimalish } from './format';
import { rateBetween } from './fx';
import { usePreferences } from './preferences';
import { useRates } from './useRates';

export interface ShownCurrency {
  /** What to label the figures with. */
  currency: string;
  /** Multiply figures by this. 1 when they stay as recorded. */
  rate: number;
  /** The rate is on its way; show neither figure yet. */
  pending: boolean;
  /** A currency was picked but has no rate from this one, so figures stay as recorded. */
  missing: boolean;
}

/** How to show figures recorded in `recorded`, given the currency picked in the header. */
export function useShownCurrency(recorded: string): ShownCurrency {
  const { prefs, display } = usePreferences();
  const base = prefs.default_currency;
  const wanted = !!display && recorded !== base;
  const { data, failureCount } = useRates(base, wanted);
  const rate = wanted ? rateBetween(recorded, base, data) : null;
  const pending = wanted && !data && failureCount === 0;
  if (rate === null) return { currency: recorded, rate: 1, pending, missing: wanted && !pending };
  return { currency: base, rate, pending: false, missing: false };
}

const times = (amount: Decimalish, rate: number) =>
  amount == null ? amount : String(toNumber(amount) * rate);

/** A budget with its limit, spend and remainder in the shown currency. Its usage is unchanged. */
export function shownBudget(budget: Budget, { currency, rate }: ShownCurrency): Budget {
  if (rate === 1) return budget;
  const range = budget.active_range;
  return {
    ...budget,
    currency,
    current_spending: times(budget.current_spending, rate),
    remaining: times(budget.remaining, rate),
    active_range: range && {
      ...range,
      limit_amount: String(toNumber(range.limit_amount) * rate),
    },
  };
}
