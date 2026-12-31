/**
 * The currency picked in the header to show every amount in (#21). It belongs to this
 * browser, like the theme, and changes the view only: nothing is saved to the server.
 */
import { useSyncExternalStore } from 'react';
import { CurrencyCode } from '@/api/types/currency';

const KEY = 'moc-display-currency';
const listeners = new Set<() => void>();

const known = (code: string | null): CurrencyCode | null =>
  Object.values(CurrencyCode).find((c) => c === code) ?? null;

function read(): CurrencyCode | null {
  try {
    return known(localStorage.getItem(KEY));
  } catch {
    return null;
  }
}

let current = read();

/** Null goes back to showing each amount in the currency it was recorded in. */
export function setDisplayCurrency(code: CurrencyCode | null): void {
  current = code;
  try {
    if (code) localStorage.setItem(KEY, code);
    else localStorage.removeItem(KEY);
  } catch {
    // storage unavailable: keep it for this visit only
  }
  listeners.forEach((fn) => fn());
}

function subscribe(fn: () => void) {
  listeners.add(fn);
  return () => {
    listeners.delete(fn);
  };
}

export const useDisplayCurrency = () => useSyncExternalStore(subscribe, () => current);
