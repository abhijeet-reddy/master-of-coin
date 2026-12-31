import { useQueryClient } from '@tanstack/react-query';
import { useRef, useState } from 'react';
import type { CurrencyCode } from '@/api/types/currency';
import { setDisplayCurrency } from '@/lib/displayCurrency';
import { ratesQuery } from '@/lib/useRates';
import { toast } from '@/ui';

/**
 * Picks the currency to show amounts in. The rates come first, so every figure on the page
 * changes at once, and nothing changes when there are none.
 */
export function useCurrencyChoice() {
  const qc = useQueryClient();
  const [loading, setLoading] = useState(false);
  const latest = useRef(0);
  const refusal = useRef(0);
  const choose = async (code: CurrencyCode | null) => {
    const turn = ++latest.current;
    toast.dismiss(refusal.current);
    try {
      if (code) {
        setLoading(true);
        await qc.fetchQuery(ratesQuery(code));
      }
      if (turn === latest.current) setDisplayCurrency(code);
    } catch {
      if (turn === latest.current)
        refusal.current = toast.error(`No ${code} rates right now`, {
          description: 'Amounts stay as they were. Try again in a minute.',
        });
    } finally {
      if (turn === latest.current) setLoading(false);
    }
  };
  return { choose, loading };
}
