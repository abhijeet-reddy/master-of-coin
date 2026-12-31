import { useContext, useMemo, type ReactNode } from 'react';
import { PreferencesContext, preferencesValue } from './preferencesContext';

/**
 * Switches the header's currency choice off for what is inside. For anything that saves an
 * amount, or compares one with a bank or a split provider: those need the recorded figure.
 */
export function RecordedAmounts({ children }: { children: ReactNode }) {
  const outer = useContext(PreferencesContext);
  const value = useMemo(() => {
    if (!outer.display) return outer;
    const saved = { ...outer.prefs, default_currency: outer.savedCurrency };
    return { ...preferencesValue(saved, null), isDefault: outer.isDefault };
  }, [outer]);
  return <PreferencesContext.Provider value={value}>{children}</PreferencesContext.Provider>;
}
