/**
 * The balance check on the people pages (#328): what is said about each side, that a missing
 * balance never reads as 0, and that a split kept out of the sync is not shown as a fault.
 */
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { MemoryRouter } from 'react-router-dom';
import { apiClient } from '@/api/client';
import {
  BalanceReasonCause,
  BalanceReasonKind,
  SplitProviderType,
  type BalanceCheck,
  type BalanceReason,
  type Person,
} from '@/api/types';
import { BalanceCheckPanel } from '@/features/people/components/BalanceCheckPanel';
import { PeopleDialogsProvider } from '@/features/people/components/PeopleDialogsProvider';
import { PeoplePage } from '@/features/people/pages/PeoplePage';
import { invalidateAfterWrite } from '@/features/transactions/hooks/useTxMutations';
import { TooltipProvider } from '@/ui';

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

const link = {
  split_provider_id: 'sp1',
  provider_type: SplitProviderType.SPLITWISE,
  external_user_id: '900002',
};
const person = {
  id: 'p1',
  name: 'Arya',
  transaction_count: 2,
  debts: [{ currency: 'EUR', owes_me: '30.00', i_owe: '0.00', net: '30.00' }],
  split_config: link,
} as unknown as Person;

const reason = (over: Partial<BalanceReason>): BalanceReason => ({
  kind: BalanceReasonKind.OnlyHere,
  title: 'Dinner',
  date: '2026-12-01T12:00:00Z',
  amount: '5.00',
  provider_amount: null,
  difference: '5.00',
  ...over,
});

const check = (over: Partial<BalanceCheck> = {}): BalanceCheck => ({
  person_id: 'p1',
  person_name: 'Arya',
  provider_type: SplitProviderType.SPLITWISE,
  matches: false,
  unavailable: null,
  currencies: [
    {
      currency: 'EUR',
      balance: '30.00',
      provider_balance: '12.00',
      difference: '18.00',
      reasons: [],
      unexplained: '18.00',
    },
  ],
  ...over,
});

const unavailable = check({
  matches: null,
  unavailable: 'Splitwise refused the sign-in. Reconnect it in Settings.',
  currencies: [{ currency: 'EUR', balance: '30.00', provider_balance: null, difference: null }],
});

let answers: Record<string, unknown>;
let requested: string[];
let client: QueryClient;

beforeEach(() => {
  answers = {};
  requested = [];
  client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  vi.spyOn(apiClient, 'get').mockImplementation(((url: string) => {
    requested.push(url);
    if (!(url in answers) && url.endsWith('/split-config'))
      return Promise.reject({ isAxiosError: true, response: { status: 404, data: {} } });
    return Promise.resolve({ data: answers[url] ?? [], headers: { 'x-total-count': '0' } });
  }) as never);
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function mount(page: React.ReactNode) {
  return render(
    <QueryClientProvider client={client}>
      <TooltipProvider>
        <MemoryRouter>{page}</MemoryRouter>
      </TooltipProvider>
    </QueryClientProvider>
  );
}

async function showPanel(answer: BalanceCheck) {
  answers['/people/p1/split-config'] = { id: 'c1', person_id: 'p1', ...link };
  answers['/people/p1/balance-check'] = answer;
  mount(
    <PeopleDialogsProvider>
      <BalanceCheckPanel person={person} />
    </PeopleDialogsProvider>
  );
  await screen.findByText(/^(Balances (match|differ)|Not available)$/, { selector: 'header *' });
  return screen.getByRole('region', { name: 'Balance check' });
}

/** The figure under a label. */
const figure = (panel: HTMLElement, label: string) =>
  within(panel).getByText(label).parentElement?.textContent;

describe('the balance check panel', () => {
  it('shows both balances and the difference', async () => {
    const panel = await showPanel(check());
    expect(panel.textContent).toContain('Balances differ');
    expect(figure(panel, 'EUR here')).toContain('30.00');
    expect(figure(panel, 'EUR here')).toContain('they owe you');
    expect(figure(panel, 'EUR on Splitwise')).toContain('12.00');
    expect(figure(panel, 'Difference')).toContain('18.00');
    expect(panel.textContent).toContain('has no single expense behind it');
  });

  it('says a missing balance is not available, never 0', async () => {
    const panel = await showPanel(unavailable);
    expect(figure(panel, 'EUR on Splitwise')).toBe('EUR on SplitwiseNot available');
    expect(figure(panel, 'Difference')).toBe('DifferenceNot available');
    expect(figure(panel, 'EUR here')).toContain('30.00');
    expect(within(panel).getByRole('status').textContent).toBe(unavailable.unavailable);
  });

  it('lists a skipped split apart from what needs a look', async () => {
    const [currency] = check().currencies;
    const panel = await showPanel(
      check({
        currencies: [
          {
            ...currency,
            unexplained: '0.00',
            reasons: [
              reason({
                title: 'Coffee',
                transaction_id: 't1',
                cause: BalanceReasonCause.SyncSkipped,
              }),
              reason({
                title: 'Taxi',
                transaction_id: 't2',
                cause: BalanceReasonCause.SyncFailed,
                error: 'Splitwise said no',
              }),
              reason({
                kind: BalanceReasonKind.OnlyOnProvider,
                title: 'Brunch',
                external_expense_id: '51',
                expense_url: 'https://www.splitwise.com/expenses/51',
                amount: null,
                provider_amount: '-8.00',
              }),
              reason({
                kind: BalanceReasonKind.OnlyOnProvider,
                cause: BalanceReasonCause.NotRemoved,
                title: 'Trashed',
                transaction_id: 't4',
                external_expense_id: '52',
              }),
            ],
          },
        ],
      })
    );
    const skipped = within(panel).getByRole('list', { name: 'Not synced on purpose in EUR' });
    expect(within(skipped).getAllByRole('listitem')).toHaveLength(1);
    expect(skipped.textContent).toContain('Coffee');

    const others = within(panel).getByRole('list', { name: 'What differs in EUR' });
    const [taxi, brunch, trashed] = within(others).getAllByRole('listitem');
    expect(taxi.textContent).toContain('Splitwise said no');
    expect(within(taxi).getByRole('link', { name: 'Taxi' }).getAttribute('href')).toBe(
      '/transactions/t2'
    );
    expect(brunch.textContent).toContain('Here none');
    expect(brunch.textContent).toContain('8.00');
    expect(
      within(brunch).getByRole('link', { name: 'Brunch on Splitwise' }).getAttribute('href')
    ).toBe('https://www.splitwise.com/expenses/51');
    // It may be in the trash, where it has no page of its own.
    expect(within(trashed).queryByRole('link', { name: 'Trashed' })).toBeNull();
    expect(panel.textContent).not.toContain('no single expense behind it');
  });

  it('shows the first reasons, then all of them', async () => {
    const [currency] = check().currencies;
    const reasons = Array.from({ length: 9 }, (_, i) =>
      reason({ title: `Split ${i}`, transaction_id: `t${i}`, cause: BalanceReasonCause.NotSynced })
    );
    const panel = await showPanel(check({ currencies: [{ ...currency, reasons }] }));
    expect(within(panel).getAllByRole('listitem')).toHaveLength(6);
    fireEvent.click(within(panel).getByRole('button', { name: 'Show all 9' }));
    expect(within(panel).getAllByRole('listitem')).toHaveLength(9);
  });

  it('is checked again after a transaction is written', async () => {
    await showPanel(check());
    const checks = () => requested.filter((u) => u === '/people/p1/balance-check').length;
    expect(checks()).toBe(1);
    invalidateAfterWrite(client);
    await waitFor(() => expect(checks()).toBe(2));
  });

  it('is left out for someone who is not linked', async () => {
    mount(<BalanceCheckPanel person={person} />);
    await waitFor(() => expect(requested).toContain('/people/p1/split-config'));
    await waitFor(() => expect(client.isFetching()).toBe(0));
    expect(screen.queryByRole('region', { name: 'Balance check' })).toBeNull();
    expect(requested).not.toContain('/people/p1/balance-check');
  });
});

describe('the people list', () => {
  const row = async (answer: BalanceCheck[]) => {
    answers['/people'] = [person];
    answers['/people/balance-checks'] = answer;
    mount(<PeoplePage />);
    const name = await screen.findByRole('link', { name: 'Arya' });
    return name.closest('li') as HTMLElement;
  };

  it('says by how much a balance differs, per currency', async () => {
    const [eur] = check().currencies;
    const usd = { ...eur, currency: 'USD', difference: '-2.50' };
    const same = { ...eur, currency: 'GBP', difference: '0.00' };
    const li = await row([check({ currencies: [eur, same, usd] })]);
    const text = await within(li).findByText(/Differs from Splitwise/);
    expect(text.textContent).toMatch(/^Differs from Splitwise by \D*18\.00 and \D*2\.50$/);
  });

  it('says when it matches and when there is no balance to compare', async () => {
    let li = await row([check({ matches: true })]);
    await within(li).findByText('Matches Splitwise');
    cleanup();
    client.clear();
    li = await row([unavailable]);
    await within(li).findByText('Splitwise balance not available');
  });
});
