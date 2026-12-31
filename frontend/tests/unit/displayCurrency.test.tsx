/**
 * The currency picked in the header (#21): every amount reads in it, the recorded one stays in
 * reach, and whatever saves an amount keeps to what was recorded.
 */
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { QueryClient, QueryClientProvider, useQuery } from '@tanstack/react-query';
import React, { type ReactNode } from 'react';
import { apiClient } from '@/api/client';
import { DEFAULT_PREFERENCES } from '@/api/types/preferences';
import { CurrencyCode } from '@/api/types/currency';
import type { Budget } from '@/api/types';
import { BudgetHealth } from '@/api/types';
import { CurrencySwitch } from '@/app/shell/CurrencySwitch';
import { buildAlerts } from '@/app/shell/alerts';
import { useMonthlyTotals, useNetWorthTotal } from '@/features/dashboard/hooks/useDashboardQueries';
import { setDisplayCurrency, useDisplayCurrency } from '@/lib/displayCurrency';
import { createFormatters } from '@/lib/format';
import { PreferencesProvider, usePreferences } from '@/lib/preferences';
import { RecordedAmounts } from '@/lib/RecordedAmounts';
import { useShownBudgets } from '@/lib/useShownBudgets';
import { Dialog, Money, SignDisplay, Toaster, TooltipProvider } from '@/ui';

/** Into pounds: a euro buys 0.85, a rupee 0.01, and dollars have no rate. */
const INTO_GBP = { currency: 'GBP', rates: { EUR: '0.85', INR: '0.01' }, missing: ['USD'] };

let get: ReturnType<typeof vi.spyOn>;

/** Newer Node versions hide jsdom's own localStorage, so bring one. */
const stored = new Map<string, string>();

beforeAll(() => {
  vi.stubGlobal('localStorage', {
    getItem: (k: string) => stored.get(k) ?? null,
    setItem: (k: string, v: string) => void stored.set(k, v),
    removeItem: (k: string) => void stored.delete(k),
  });
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    }
  );
  Element.prototype.scrollIntoView = () => undefined;
  Element.prototype.hasPointerCapture = () => false;
});

beforeEach(() => {
  document.documentElement.classList.add('rm');
  get = vi.spyOn(apiClient, 'get').mockImplementation(((url: string) =>
    Promise.resolve({
      data: url === '/exchange-rates/into' ? INTO_GBP : [],
      headers: {},
    })) as never);
});

afterEach(() => {
  cleanup();
  act(() => setDisplayCurrency(null));
  stored.clear();
  vi.restoreAllMocks();
});

/** The app's own wiring: the stored choice feeds the preferences everything reads. */
function Shell({ children }: { children: ReactNode }) {
  const display = useDisplayCurrency();
  return (
    <PreferencesProvider prefs={DEFAULT_PREFERENCES} display={display}>
      <TooltipProvider>{children}</TooltipProvider>
      <Toaster />
    </PreferencesProvider>
  );
}

function mount(children: ReactNode, display: CurrencyCode | null = CurrencyCode.GBP) {
  act(() => setDisplayCurrency(display));
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={client}>
      <Shell>{children}</Shell>
    </QueryClientProvider>
  );
}

const figures = (root: Element) =>
  [...root.querySelectorAll('data')].map((d) => d.textContent ?? '');

describe('Money with a currency picked', () => {
  it('converts a recorded amount and keeps the original for hover and screen readers', async () => {
    const { container } = mount(<Money amount="-20.00" currency="EUR" sign={SignDisplay.Always} />);
    await waitFor(() => expect(figures(container)).toEqual(['-£17.00']));
    expect(container.querySelector('.sr-only')?.textContent).toBe(', from -€20.00 at 0.8500');
    fireEvent.pointerMove(screen.getByText('-£17.00'), { pointerType: 'mouse' });
    expect((await screen.findByRole('tooltip')).textContent).toBe('from -€20.00 at 0.8500');
  });

  it('shows neither figure until the rate is in', () => {
    const { container } = mount(<Money amount={20} currency="EUR" />);
    expect(figures(container)).toEqual([]);
  });

  it('swaps a figure with the equivalent printed under it', () => {
    const { container } = mount(
      <Money amount={20} currency="EUR" converted={{ amount: 17, currency: 'GBP' }} />
    );
    expect(figures(container)).toEqual(['£17.00']);
    expect(container.textContent).toContain('from €20.00');
  });

  it('keeps the recorded amount when there is no rate', async () => {
    const { container } = mount(<Money amount={20} currency="USD" />);
    await waitFor(() => expect(figures(container)).toEqual(['$20.00']));
  });

  it('leaves an amount already in that currency alone', () => {
    const { container } = mount(<Money amount={20} currency="GBP" />);
    expect(figures(container)).toEqual(['£20.00']);
    expect(get).not.toHaveBeenCalled();
  });

  it('shows amounts as recorded when nothing is picked', () => {
    const { container } = mount(<Money amount={20} currency="GBP" />, null);
    expect(figures(container)).toEqual(['£20.00']);
  });
});

describe('what keeps the recorded amounts', () => {
  function Base() {
    const { prefs, fmt } = usePreferences();
    return <p>{`${prefs.default_currency} ${fmt.money(5)}`}</p>;
  }

  it('dialogs, and anything marked as recorded', () => {
    mount(
      <>
        <RecordedAmounts>
          <Base />
        </RecordedAmounts>
        <Dialog open onOpenChange={() => undefined} title="Edit">
          <Money amount={20} currency="EUR" />
          <Money amount={7} />
        </Dialog>
      </>
    );
    expect(screen.getByText('EUR €5.00')).toBeTruthy();
    expect(figures(screen.getByRole('dialog'))).toEqual(['€20.00', '€7.00']);
  });
});

describe('totals', () => {
  function Totals() {
    useNetWorthTotal();
    useMonthlyTotals();
    return null;
  }
  const params = (url: string) =>
    get.mock.calls.filter((c: unknown[]) => c[0] === url).map((c: unknown[]) => c[1]);

  it('are asked for in the picked currency, and as before without one', async () => {
    mount(<Totals />, null);
    await waitFor(() => expect(params('/analytics/net-worth')).toEqual([{ params: {} }]));
    expect(params('/analytics/monthly')).toEqual([{ params: { months: 12 } }]);
    act(() => setDisplayCurrency(CurrencyCode.GBP));
    await waitFor(() =>
      expect(params('/analytics/net-worth')[1]).toEqual({ params: { currency: 'GBP' } })
    );
    expect(params('/analytics/monthly')[1]).toEqual({ params: { months: 12, currency: 'GBP' } });
  });
});

describe('budgets', () => {
  const budget: Budget = {
    id: 'b1',
    name: 'Food',
    filters: {},
    active_range: {
      id: 'r1',
      budget_id: 'b1',
      limit_amount: '500.00',
      period: 'MONTHLY',
      start_date: '2026-12-01',
      end_date: '2026-12-31',
    },
    current_spending: '600.00',
    remaining: '-100.00',
    percentage_used: 120,
    status: BudgetHealth.Over,
    currency: 'EUR',
  };
  function Shown() {
    const { data, isPending } = useShownBudgets(
      useQuery({ queryKey: ['b'], queryFn: () => Promise.resolve([budget]) })
    );
    const b = data?.[0];
    if (!b) return <p>{isPending ? 'waiting' : 'none'}</p>;
    return (
      <p>
        {[
          b.active_range?.limit_amount,
          b.current_spending,
          b.remaining,
          b.percentage_used,
          b.currency,
        ].join(' ')}
      </p>
    );
  }

  it('convert limit, spend and remainder with one rate, and never the usage', async () => {
    mount(<Shown />);
    expect(screen.getByText('waiting')).toBeTruthy();
    expect(await screen.findByText('425 510 -85 120 GBP')).toBeTruthy();
  });

  it('stay as they are when there are no rates', async () => {
    get.mockRejectedValue(new Error('down'));
    mount(<Shown />);
    expect(await screen.findByText('500.00 600.00 -100.00 120 EUR')).toBeTruthy();
  });

  it('name the overspend in the alert in their own currency', () => {
    const fmt = createFormatters({ ...DEFAULT_PREFERENCES, default_currency: 'GBP' });
    const [alert] = buildAlerts({ fmt, base: 'GBP', budgets: [budget] });
    expect(alert.value).toBe('€100.00');
  });
});

describe('the header menu', () => {
  const trigger = () => screen.getByRole('button', { name: /^Show amounts in/ });
  const pick = async (name: RegExp) => {
    fireEvent.keyDown(trigger(), { key: 'Enter' });
    fireEvent.click(await screen.findByRole('menuitemradio', { name }));
  };

  it('converts the page, remembers the choice and goes back', async () => {
    const { container } = mount(
      <>
        <CurrencySwitch />
        <Money amount={20} currency="EUR" />
      </>,
      null
    );
    expect(trigger().getAttribute('aria-label')).toBe('Show amounts in: original currencies');
    await pick(/^GBP/);
    await waitFor(() => expect(figures(container)).toEqual(['£17.00']));
    expect(trigger().getAttribute('aria-label')).toBe('Show amounts in: British Pound');
    expect(stored.get('moc-display-currency')).toBe('GBP');

    await pick(/^Original/);
    await waitFor(() => expect(figures(container)).toEqual(['€20.00']));
    expect(stored.has('moc-display-currency')).toBe(false);
  });

  it('changes nothing and says so when there are no rates', async () => {
    get.mockRejectedValue(new Error('down'));
    const { container } = mount(
      <>
        <CurrencySwitch />
        <Money amount={20} />
      </>,
      null
    );
    await pick(/^GBP/);
    expect(await screen.findByText('No GBP rates right now')).toBeTruthy();
    expect(figures(container)).toEqual(['€20.00']);
    expect(stored.has('moc-display-currency')).toBe(false);
  });
});
