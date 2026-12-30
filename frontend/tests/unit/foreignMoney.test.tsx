/**
 * A figure that is not in the primary currency shows its primary-currency equivalent on
 * hover (#22), and nothing changes for figures that are, or that already print one.
 */

import { afterEach, beforeAll, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, renderHook, screen, waitFor } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import React from 'react';
import { apiClient } from '@/api/client';
import { keys } from '@/api/keys';
import { useRates } from '@/lib/useRates';
import { Money, SignDisplay, TooltipProvider, type MoneyProps } from '@/ui';

beforeAll(() => {
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    }
  );
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const rates = () =>
  vi.spyOn(apiClient, 'get').mockResolvedValue({
    data: { currency: 'EUR', rates: { GBP: '1.25', INR: '0.01' }, missing: ['USD'] },
  });

function mount(...figures: MoneyProps[]) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={client}>
      <TooltipProvider>
        {figures.map((f, i) => (
          <Money key={i} {...f} />
        ))}
      </TooltipProvider>
    </QueryClientProvider>
  );
}

const hover = (text: string) =>
  fireEvent.pointerMove(screen.getByText(text), { pointerType: 'mouse' });

describe('primary currency on hover (#22)', () => {
  it('shows the equivalent and the rate when a foreign figure is hovered', async () => {
    rates();
    mount({ amount: '-40.00', currency: 'GBP', sign: SignDisplay.Always });
    expect(screen.queryByRole('tooltip')).toBeNull();
    hover('-\u00a340.00');
    const tip = await screen.findByRole('tooltip');
    await waitFor(() => expect(tip.textContent).toBe('approx. -\u20ac50.00 at 1.2500'));
  });

  it('gives screen readers the equivalent without a hover', async () => {
    rates();
    const { container } = mount({ amount: 500, currency: 'INR', sign: SignDisplay.Never });
    await waitFor(() =>
      expect(container.querySelector('.sr-only')?.textContent).toBe(
        ', approx. \u20ac5.00 at 0.0100'
      )
    );
  });

  it('says so when there is no rate, rather than showing a wrong figure', async () => {
    rates();
    mount({ amount: 10, currency: 'USD' });
    hover('$10.00');
    const tip = await screen.findByRole('tooltip');
    await waitFor(() => expect(tip.textContent).toBe('No USD to EUR rate available'));
  });

  it('asks for the rates once, however many foreign figures there are', async () => {
    const get = rates();
    const { container } = mount(
      { amount: 1, currency: 'GBP' },
      { amount: 2, currency: 'GBP' },
      { amount: 3, currency: 'INR' }
    );
    await waitFor(() => expect(container.querySelectorAll('.sr-only')).toHaveLength(3));
    expect(get).toHaveBeenCalledTimes(1);
  });

  it.each<[string, MoneyProps]>([
    ['is in the primary currency', { amount: 10, currency: 'EUR' }],
    ['has no currency of its own', { amount: 10 }],
    ['is zero', { amount: 0, currency: 'GBP' }],
    [
      'prints its equivalent underneath',
      { amount: 10, currency: 'GBP', converted: { amount: 12.5, currency: 'EUR' } },
    ],
    ['has its equivalent printed beside it', { amount: 10, currency: 'GBP', converted: null }],
  ])('adds nothing when the figure %s', (_name, figure) => {
    const get = rates();
    const { container } = mount(figure);
    expect(container.querySelector('[data-foreign-money]')).toBeNull();
    expect(get).not.toHaveBeenCalled();
  });
});

describe('rates into the primary currency (#297)', () => {
  it("shows the server's figure, from the rate it converts with", async () => {
    const get = vi.spyOn(apiClient, 'get').mockResolvedValue({
      data: { currency: 'EUR', rates: { GBP: '1.175' }, missing: [] },
    });
    const { container } = mount({ amount: 1500, currency: 'GBP' });
    await waitFor(() =>
      expect(container.querySelector('.sr-only')?.textContent).toBe(
        ', approx. \u20ac1,762.50 at 1.1750'
      )
    );
    expect(get).toHaveBeenCalledWith('/exchange-rates/into', { params: { currency: 'EUR' } });
  });

  it.each([
    ['asks again soon when a rate was missing', ['USD'], 1],
    ['keeps a complete table for the hour', [], 0],
  ])('%s', (_name, missing, calls) => {
    const get = rates();
    const client = new QueryClient();
    client.setQueryData(
      keys.exchangeRates('EUR'),
      { base: 'EUR', rates: { GBP: 1.25 }, missing },
      { updatedAt: Date.now() - 2 * 60_000 }
    );
    renderHook(() => useRates('EUR'), {
      wrapper: ({ children }) => (
        <QueryClientProvider client={client}>{children}</QueryClientProvider>
      ),
    });
    expect(get).toHaveBeenCalledTimes(calls);
  });
});
