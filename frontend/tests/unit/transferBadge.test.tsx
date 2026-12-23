/**
 * The transfer badge in the transaction list says which way the money went in WORDS (#86).
 *
 * The old list prefixed the linked account with an arrow glyph: one pointing right for the
 * leg that sent money, one pointing left for the leg that received it. Arrows are banned in
 * UI copy, and the direction they carried has to survive without them. So these tests mount
 * the real `TxBadges` on both legs of a real `ledgerRow` and read the text a person sees.
 */

import { afterEach, describe, expect, it } from 'vitest';
import { cleanup, render } from '@testing-library/react';
import React from 'react';
import { AccountType, type Account, type Transaction } from '@/api/types';
import { ledgerRow, type LedgerContext } from '@/features/transactions/lib/ledger';
import { TxBadges } from '@/features/transactions/components/TxBadges';

afterEach(cleanup);

const acct = (id: string, name: string): Account => ({
  id,
  name,
  account_type: AccountType.CHECKING,
  currency: 'EUR' as Account['currency'],
  balance: 0,
  is_active: true,
});

const ctx: LedgerContext = {
  base: 'EUR',
  rates: {},
  accounts: new Map([
    ['cur', acct('cur', 'Current')],
    ['sav', acct('sav', 'Savings')],
  ]),
  categories: new Map(),
};

const leg = (accountId: string, amount: string, linkedName: string): Transaction => ({
  id: `t-${accountId}`,
  user_id: 'u',
  account_id: accountId,
  title: 'Move to savings',
  amount,
  date: '2026-09-25T10:00:00Z',
  created_at: '',
  updated_at: '',
  transfer_info: {
    transfer_id: 'tr1',
    linked_account_id: accountId === 'cur' ? 'sav' : 'cur',
    linked_account_name: linkedName,
    linked_amount: '250.00',
  },
});

/** Any arrow a font can draw, plus the ASCII stand-ins. */
const ARROWS = /[\u2190-\u21FF\u27F0-\u27FF\u2900-\u297F\u2B00-\u2B2F\u2B4D-\u2B5F]|->|<-|=>/;

function badgeText(tx: Transaction): string {
  const { container } = render(<TxBadges row={ledgerRow(tx, ctx)} base="EUR" />);
  return (container.textContent ?? '').replace(/\s+/g, ' ').trim();
}

describe('transfer badge (#86)', () => {
  it('names the account the money went TO on the leg that sent it', () => {
    const text = badgeText(leg('cur', '-250.00', 'Savings'));
    expect(text).toBe('Transfer to Savings');
    expect(text).not.toMatch(ARROWS);
  });

  it('names the account the money came FROM on the leg that received it', () => {
    const text = badgeText(leg('sav', '250.00', 'Current'));
    expect(text).toBe('Transfer from Current');
    expect(text).not.toMatch(ARROWS);
  });

  it('keeps the icon decorative, so a screen reader hears only the words', () => {
    const { container } = render(
      <TxBadges row={ledgerRow(leg('cur', '-250.00', 'Savings'), ctx)} base="EUR" />
    );
    const svgs = container.querySelectorAll('svg');
    expect(svgs.length).toBeGreaterThan(0);
    svgs.forEach((svg) => expect(svg.getAttribute('aria-hidden')).toBe('true'));
  });
});
