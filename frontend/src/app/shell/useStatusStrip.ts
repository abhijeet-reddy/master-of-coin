import { useMemo } from 'react';
import { useQuery } from '@tanstack/react-query';
import { getMonthlyTotals } from '@/api/analytics';
import { listJobs } from '@/api/jobs';
import { keys } from '@/api/keys';
import {
  useAccountsWithArchived,
  useBudgetList,
  useNetWorthTotal,
  useRecentTransactions,
} from '@/features/dashboard/hooks/useDashboardQueries';
import { useDueVests } from '@/features/accounts/hooks/useVests';
import { useWaitingLinks } from '@/features/transactions';
import { toNumber } from '@/lib/format';
import { debtTotals } from '@/lib/debtCurrency';
import { usePreferences } from '@/lib/preferences';
import { convert } from '@/lib/fx';
import { txCurrency } from '@/lib/txCurrency';
import { usePeopleWithBalances } from '@/lib/useDebtBalances';
import { useRates } from '@/lib/useRates';
import {
  buildAlerts,
  LARGE_SPEND,
  countBudgets,
  latestSync,
  type BudgetCounts,
  type StripAlert,
} from './alerts';
import type { BackgroundJobSummary } from '@/api/types/jobs';

export interface StatusStripData {
  netWorth: number | null;
  monthLabel: string;
  monthNet: number | null;
  budgets: BudgetCounts | null;
  lastSync: BackgroundJobSummary | null;
  syncLoaded: boolean;
  alerts: StripAlert[];
}

const JOB_PARAMS = { limit: 20 };
const MINUTE = 60_000;

/** Everything the status strip shows. Each slot degrades to "--" on its own if its query fails. */
export function useStatusStrip(): StatusStripData {
  const { fmt, prefs, display, savedCurrency } = usePreferences();
  const netWorth = useNetWorthTotal();
  const recent = useRecentTransactions();
  const budgets = useBudgetList();
  const monthly = useQuery({
    queryKey: keys.analytics.monthly(1, display),
    queryFn: () => getMonthlyTotals(1, display),
    staleTime: MINUTE,
  });
  const jobs = useQuery({
    queryKey: keys.jobs.list(JOB_PARAMS),
    queryFn: () => listJobs(JOB_PARAMS),
    staleTime: MINUTE,
    refetchInterval: 5 * MINUTE,
  });
  // Archived ones too: their recent spends need a currency to be judged.
  const accounts = useAccountsWithArchived();
  const people = usePeopleWithBalances();
  const dueVests = useDueVests();
  const waiting = useWaitingLinks();
  const base = prefs.default_currency;
  const currencyOf = useMemo(() => {
    const byId = new Map((accounts.data ?? []).map((a) => [a.id, String(a.currency)] as const));
    return (id: string) => byId.get(id);
  }, [accounts.data]);
  const foreign =
    base !== savedCurrency ||
    !!recent.data?.some((t) => (txCurrency(t, currencyOf) ?? base) !== base);
  const rates = useRates(base, foreign);

  return useMemo(() => {
    const month = monthly.data?.[monthly.data.length - 1];
    const lastSync = latestSync(jobs.data);
    const nw = toNumber(netWorth.data?.total);
    const net = toNumber(month?.net);
    return {
      netWorth: Number.isFinite(nw) ? nw : null,
      monthLabel: month ? monthName(month.month) : monthName(null),
      monthNet: Number.isFinite(net) ? net : null,
      budgets: budgets.data ? countBudgets(budgets.data) : null,
      lastSync,
      syncLoaded: jobs.isSuccess,
      alerts: buildAlerts({
        budgets: budgets.data,
        recent: recent.data,
        currencyOf,
        base,
        rates: rates.data,
        inBase: !!display,
        // Without a rate no spend can be called large.
        largeSpend: convert(LARGE_SPEND, savedCurrency, base, rates.data) ?? Infinity,
        owedToMe: people.data ? debtTotals(people.data.map((p) => p.balance)).owedToMe : undefined,
        dueVests: dueVests.data,
        linksWaiting: waiting.data?.length,
        lastSync,
        fmt,
      }),
    };
  }, [
    netWorth.data,
    recent.data,
    budgets.data,
    monthly.data,
    jobs.data,
    jobs.isSuccess,
    currencyOf,
    base,
    display,
    savedCurrency,
    rates.data,
    people.data,
    dueVests.data,
    waiting.data,
    fmt,
  ]);
}

function monthName(ym: string | null): string {
  const d = ym ? new Date(`${ym}-01T00:00:00`) : new Date();
  return Number.isNaN(d.getTime()) ? 'Month' : d.toLocaleString('en', { month: 'short' });
}
