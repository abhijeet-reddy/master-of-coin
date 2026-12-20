import { describe, expect, it } from 'vitest';
import { renderHook } from '@testing-library/react';
import { MemoryRouter } from 'react-router-dom';
import type { ReactNode } from 'react';
import { useTransactionFilters } from '@/features/transactions/hooks/useTransactionFilters';
import { PAGE_SIZE, UNCATEGORISED } from '@/features/transactions/lib/filters';

/**
 * #78: the account-detail ledger must send its filters to the server with the
 * pinned account, not filter the rows already loaded. AccountLedger queries
 * `useTransactionList(f.params)`, so every active filter has to be in `params`.
 */
function accountScope(search: string) {
  const wrapper = ({ children }: { children: ReactNode }) => (
    <MemoryRouter initialEntries={[`/accounts/acc1${search}`]}>{children}</MemoryRouter>
  );
  return renderHook(() => useTransactionFilters({ accountId: 'acc1', canAdd: true }), {
    wrapper,
  }).result.current;
}

describe('account ledger filters (#78)', () => {
  it('sends every active filter to the server with the pinned account', () => {
    const f = accountScope(
      `?category=c1,${UNCATEGORISED}&dir=out&min=5&max=50&paid=only&from=2026-01-01&to=2026-03-31&q=tesco&splits=1&transfer=1&person=p1`
    );
    expect(f.params).toMatchObject({
      account_id: 'acc1',
      category_id: `c1,${UNCATEGORISED}`,
      sign: 'negative',
      min_amount: -50,
      max_amount: -5,
      paid_by_others: 'only',
      search: 'tesco',
      has_splits: true,
      in_transfer: true,
      person_id: 'p1',
      limit: PAGE_SIZE,
      offset: 0,
    });
    expect(f.params.start_date).toBe(new Date(2026, 0, 1).toISOString());
    expect(f.params.end_date).toBe(new Date(new Date(2026, 3, 1).getTime() - 1).toISOString());
  });

  it('ignores an Account filter in the URL: the page account always wins', () => {
    const f = accountScope('?account=other1,other2&category=c1');
    expect(f.filters.account).toEqual([]);
    expect(f.params.account_id).toBe('acc1');
    expect(f.params.category_id).toBe('c1');
  });

  it('pages on the server, so a filter is never limited to the loaded page', () => {
    const f = accountScope('?category=c1&page=2');
    expect(f.params).toMatchObject({
      account_id: 'acc1',
      category_id: 'c1',
      offset: PAGE_SIZE,
    });
  });
});
