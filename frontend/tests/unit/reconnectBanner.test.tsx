// @vitest-environment jsdom
import { cleanup, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ReconnectBanner } from '@/features/accounts';
import { createFormatters } from '@/lib/format';

const h = vi.hoisted(() => ({ banks: [] as unknown[] }));

vi.mock('@/lib/preferences', async (orig) => ({
  ...(await orig<object>()),
  usePreferences: () => ({ fmt: createFormatters() }),
}));
vi.mock('@/features/accounts/hooks/useAccountQueries', async (orig) => ({
  ...(await orig<object>()),
  useAllAccounts: () => ({
    data: [
      { id: 'a', name: 'Current' },
      { id: 'b', name: 'Savings' },
    ],
  }),
  useBankProviders: () => ({ data: h.banks }),
}));
vi.mock('@/features/accounts/hooks/useAccountMutations', async (orig) => ({
  ...(await orig<object>()),
  useConnectBank: () => ({ isPending: false, mutate: vi.fn() }),
}));

const bank = (account_id: string, consent_expires_at: string, extra = {}) => ({
  account_id,
  is_active: true,
  disconnected_at: null,
  consent_expires_at,
  reconnect_due: true,
  ...extra,
});
const show = (...banks: unknown[]) => {
  h.banks = banks;
  render(<ReconnectBanner />);
};

describe('ReconnectBanner before the consent lapses (#169)', () => {
  afterEach(cleanup);

  it('stays away until the server says a reconnect is due', () => {
    show(bank('a', '2099-03-05T12:00:00Z', { reconnect_due: false }));
    expect(screen.queryByRole('region')).toBeNull();
  });

  it('names the date and the account', () => {
    show(bank('a', '2099-03-05T12:00:00Z'));
    screen.getByText('Reconnect before 5 Mar 2099');
    screen.getByText(/Reconnect Current to keep it syncing\./);
    screen.getByRole('button', { name: 'Reconnect Current' });
  });

  it('leads with the soonest of several and dates each', () => {
    show(bank('a', '2099-03-07T12:00:00Z'), bank('b', '2099-03-05T12:00:00Z'));
    screen.getByText('Reconnect before 5 Mar 2099');
    screen.getByText(/until 5 Mar 2099 for Savings and 7 Mar 2099 for Current\./);
  });

  it('says access ended once the date has passed', () => {
    show(bank('a', '2020-03-05T12:00:00Z'));
    screen.getByText('Bank access ended on 5 Mar 2020');
  });

  it('keeps an expired connection in its own prompt', () => {
    show(bank('a', '2020-03-05T12:00:00Z', { is_active: false, reconnect_due: false }));
    screen.getByRole('region', { name: 'Bank needs you to reconnect' });
    expect(screen.queryByText(/Bank access ended/)).toBeNull();
  });
});
