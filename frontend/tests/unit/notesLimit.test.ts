/** #337: the forms accepted notes of 1001 to 2000 characters, which the server refuses. */
import { describe, expect, it } from 'vitest';
import {
  txFormDefaults,
  txFormSchema,
  TxFormMode,
} from '@/features/transactions/forms/transactionForm';
import { transferSchema } from '@/features/transactions/forms/transferForm';

const transaction = (notes: string) =>
  txFormSchema.safeParse({
    ...txFormDefaults({ mode: TxFormMode.Create, baseCurrency: 'EUR', defaultAccountId: 'acc' }),
    title: 'Lunch',
    amount: '30',
    date: '2026-09-25',
    time: '13:00',
    notes,
  });

const transfer = (notes: string) =>
  transferSchema.safeParse({
    from_account_id: 'a',
    to_account_id: 'b',
    amount: '30',
    to_amount: '',
    different: false,
    cross: false,
    date: '2026-09-25',
    time: '13:00',
    title: '',
    notes,
    category_id: '',
  });

describe.each([
  ['transaction form', transaction],
  ['transfer form', transfer],
])('notes limit on the %s', (_, parse) => {
  it('takes 1000 characters, as the server does', () => {
    expect(parse('n'.repeat(1000)).success).toBe(true);
  });

  it.each([1001, 2000])('refuses %i characters, on the notes field', (length) => {
    const r = parse('n'.repeat(length));
    expect(r.error?.issues.map((i) => [i.path, i.message])).toEqual([
      [['notes'], 'Keep notes to 1000 characters or fewer'],
    ]);
  });

  it('counts an emoji as one character, as the server does', () => {
    expect(parse('🍕'.repeat(1000)).success).toBe(true);
    expect(parse('🍕'.repeat(1001)).success).toBe(false);
  });

  it('does not count surrounding space, which is not sent', () => {
    expect(parse(`  ${'n'.repeat(1000)}\n`).success).toBe(true);
  });
});
