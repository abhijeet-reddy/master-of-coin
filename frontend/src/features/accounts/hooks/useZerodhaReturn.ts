import { useQueryClient } from '@tanstack/react-query';
import { useEffect, useRef } from 'react';
import { useLocation, useNavigate } from 'react-router-dom';
import { keys } from '@/api/keys';
import { toast } from '@/ui';
import { readZerodhaReturn, withoutZerodhaReturn } from '../lib/zerodhaConnect';
import { refreshAccounts } from './useAccountMutations';

/** Mounted once in the shell: says how a sign-in at Zerodha ended, and tidies the address. */
export function useZerodhaReturn() {
  const { pathname, search } = useLocation();
  const navigate = useNavigate();
  const qc = useQueryClient();
  // The effect can run twice for one landing.
  const handled = useRef<string | null>(null);
  useEffect(() => {
    const result = readZerodhaReturn(search);
    if (!result) {
      handled.current = null;
      return;
    }
    if (handled.current === search) return;
    handled.current = search;
    refreshAccounts(qc, [keys.investmentProviders]);
    const { ok, title, description } = result;
    (ok ? toast.success : toast.error)(title, { description });
    void navigate({ pathname, search: withoutZerodhaReturn(search) }, { replace: true });
  }, [pathname, search, navigate, qc]);
}
