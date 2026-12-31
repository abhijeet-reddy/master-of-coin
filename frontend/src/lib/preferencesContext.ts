import { createContext } from 'react';
import { DEFAULT_PREFERENCES, type UserPreferences } from '@/api/types/preferences';
import { createFormatters, type Formatters } from './format';

export interface PreferencesValue {
  /** `default_currency` is the one on show: the header's choice, else the saved default. */
  prefs: UserPreferences;
  fmt: Formatters;
  /** True while the server value has not arrived and defaults are in use. */
  isDefault: boolean;
  /** The header's choice. Null: every amount shows in the currency it was recorded in. */
  display: string | null;
  /** The saved default currency, whatever is on show. Budget limits are in it. */
  savedCurrency: string;
}

export function preferencesValue(
  saved: UserPreferences | undefined,
  display: string | null
): PreferencesValue {
  const own = saved ?? DEFAULT_PREFERENCES;
  const prefs = display ? { ...own, default_currency: display } : own;
  return {
    prefs,
    fmt: createFormatters(prefs),
    isDefault: !saved,
    display,
    savedCurrency: own.default_currency,
  };
}

export const PreferencesContext = createContext<PreferencesValue>(
  preferencesValue(undefined, null)
);
