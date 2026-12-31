import type { Decimalish } from './format';

export interface Figure {
  amount: Decimalish;
  currency: string;
}

/**
 * A recorded figure and its converted twin, printed together: which leads, and how the other
 * is introduced. The converted one leads while a currency is picked in the header.
 */
export function figurePair(recorded: Figure, converted: Figure | null, display: string | null) {
  return display && converted
    ? { lead: converted, second: recorded, word: 'from' }
    : { lead: recorded, second: converted, word: 'approx.' };
}
