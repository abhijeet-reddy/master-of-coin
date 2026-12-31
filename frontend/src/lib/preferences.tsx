/**
 * Preferences context: the user's server-side display preferences plus the
 * formatters bound to them. The app root feeds it from GET /preferences; until
 * that loads (or when it fails) the defaults apply: EUR, DD/MM/YYYY, en-US, Monday.
 */
import { useContext, useMemo, type ReactNode } from 'react';
import type { UserPreferences } from '@/api/types/preferences';
import { PreferencesContext, preferencesValue, type PreferencesValue } from './preferencesContext';

export type { PreferencesValue } from './preferencesContext';

export function PreferencesProvider({
  prefs,
  display = null,
  children,
}: {
  prefs: UserPreferences | undefined;
  /** Shows every amount in this currency instead of the recorded one. */
  display?: string | null;
  children: ReactNode;
}) {
  const value = useMemo(() => preferencesValue(prefs, display), [prefs, display]);
  return <PreferencesContext.Provider value={value}>{children}</PreferencesContext.Provider>;
}

// eslint-disable-next-line react-refresh/only-export-components
export function usePreferences(): PreferencesValue {
  return useContext(PreferencesContext);
}
