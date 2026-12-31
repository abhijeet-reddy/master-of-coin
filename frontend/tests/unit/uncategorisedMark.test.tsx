/**
 * A transaction without a category is marked with a warning icon and the word "Uncategorised"
 * (#369). Transfers have no category on purpose, and a category without an emoji keeps the plain
 * tag icon, so neither may ever look like the warning.
 */

import { afterEach, describe, expect, it } from 'vitest';
import { cleanup, render } from '@testing-library/react';
import React from 'react';
import type { Category, Transaction } from '@/api/types';
import { activityRows } from '@/features/dashboard/lib/dashboardModel';
import { TxTile } from '@/features/transactions/components/TxTile';
import { Uncategorised } from '@/features/transactions/components/Uncategorised';
import { ledgerRow, type LedgerContext } from '@/features/transactions/lib/ledger';
import { categoryText, needsCategory, partViews } from '@/features/transactions/lib/parts';

afterEach(cleanup);

const category = (id: string, name: string, icon: string): Category => ({
  id,
  name,
  icon,
  color: '#123456',
  created_at: '',
});
const list = [
  category('food', 'Food', '🍜'),
  category('plain', 'Plain', ''),
  category('home', 'Home', ''),
];
const ctx: LedgerContext = {
  base: 'EUR',
  rates: {},
  accounts: new Map(),
  categories: new Map(list.map((c) => [c.id, c])),
};

const tx = (over: Partial<Transaction> = {}): Transaction => ({
  id: 't',
  user_id: 'u',
  account_id: 'a',
  title: 'Coffee',
  amount: '-30.00',
  date: '2026-09-25T10:00:00Z',
  created_at: '',
  updated_at: '',
  ...over,
});
const part = (id: string, category_id: string | null) => ({
  id,
  category_id,
  amount: '-10.00',
  note: null,
});
const transfer = tx({
  transfer_info: {
    transfer_id: 'tr',
    linked_account_id: 'b',
    linked_account_name: 'Savings',
    linked_amount: '30.00',
  },
});

/** The icon in a row's tile: lucide names each one in its class. */
function tile(t: Transaction): string {
  const { container } = render(<TxTile row={ledgerRow(t, ctx)} />);
  const svg = container.querySelector('svg');
  const icon = [...(svg?.classList ?? [])].find((c) => /^lucide-(triangle|tag|arrow)/.test(c));
  return icon ?? container.textContent ?? '';
}

describe('uncategorised mark (#369)', () => {
  it('warns only when a category is missing', () => {
    expect(tile(tx())).toBe('lucide-triangle-alert');
    expect(tile(tx({ category_id: 'food' }))).toBe('🍜');
  });

  it('keeps the tag icon for a category without an emoji', () => {
    expect(tile(tx({ category_id: 'plain' }))).toBe('lucide-tag');
  });

  it('never marks a transfer', () => {
    expect(needsCategory(transfer)).toBe(false);
    expect(tile(transfer)).toMatch(/^lucide-arrow/);
  });

  it('marks a divided transaction only while a part has no category', () => {
    const missing = tx({ parts: [part('1', 'food'), part('2', null)] });
    const whole = tx({ parts: [part('1', 'food'), part('2', 'home')] });
    expect(tile(missing)).toBe('lucide-triangle-alert');
    expect(tile(whole)).toBe('lucide-tag');
    expect(partViews(missing, ctx.categories).map((p) => p.uncategorised)).toEqual([false, true]);
  });

  it('names the missing category however many parts there are', () => {
    const parts = [part('1', 'food'), part('2', 'home'), part('3', null)];
    expect(categoryText(tx({ parts }), ctx.categories)).toBe('Uncategorised + 2 more');
  });

  it('marks the same rows in recent activity', () => {
    const rows = activityRows([tx(), tx({ category_id: 'plain' }), transfer], [], list);
    expect(rows.map((r) => r.uncategorised)).toEqual([true, false, false]);
  });

  it('says it in words and keeps the icon decorative', () => {
    const { container } = render(<Uncategorised />);
    expect(container.textContent).toBe('Uncategorised');
    expect(container.querySelector('svg')?.getAttribute('aria-hidden')).toBe('true');
  });
});
