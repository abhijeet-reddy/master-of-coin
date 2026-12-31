/** The questions about Splitwise and SplitPro in an import review (#365). */
import { describe, expect, it } from 'vitest';
import type { ParsedTransaction } from '@/api/types';
import { SplitProviderType } from '@/api/types';
import { importMatchRows, linkCounts, sharedPicks } from '@/features/transactions/lib/importLinks';
import { buildBankImport, buildBulkRequest } from '@/features/transactions/lib/importModel';
import type { SplitDraft } from '@/features/transactions/lib/importSplits';
import { LinkState, type LinkChoice, type LinkPart } from '@/features/transactions/lib/linkChoices';

const row = (temp_id: string, amount = '-30.00'): ParsedTransaction => ({
  temp_id,
  title: ` ${temp_id} `,
  amount,
  date: '2026-12-24T12:00:00Z',
  is_valid: true,
  is_potential_duplicate: false,
});
const draft = (amount: string, person_id = 'arya'): SplitDraft => ({
  groupId: '',
  people: [{ person_id, amount }],
  mode: 'manual',
});
const part = (value: LinkChoice | null, provider = SplitProviderType.SPLITWISE): LinkPart => ({
  provider,
  state: LinkState.Ready,
  value,
  who: 'Arya',
});
const link = (expense_id: string): LinkChoice => ({ action: 'link', expense_id });
const ROWS = [row('a'), row('b'), row('c')];

describe('importMatchRows', () => {
  it('looks for the ticked rows with a finished split', () => {
    const rows = [row('ok'), row('unticked'), row('plain'), row('open'), row('over')];
    const splits = {
      ok: draft('10'),
      unticked: draft('10'),
      open: draft('10', ''),
      over: draft('31'),
    };
    const found = importMatchRows('acc', rows, new Set(['ok', 'plain', 'open', 'over']), splits);
    expect(found).toEqual([
      {
        key: 'ok',
        title: 'ok',
        amount: -30,
        date: '2026-12-24T12:00:00Z',
        account_id: 'acc',
        splits: [{ person_id: 'arya', amount: 10 }],
      },
    ]);
  });
});

describe('sharedPicks', () => {
  it('names the second row that links to an entry', () => {
    const parts = { a: [part(link('1'))], b: [part({ action: 'create' })], c: [part(link('1'))] };
    expect(sharedPicks(ROWS, parts)).toEqual([
      { n: 3, title: 'c', reason: 'Row 1 links to the same entry on Splitwise' },
    ]);
  });

  it('knows that two providers can use the same id', () => {
    const parts = { a: [part(link('1'))], b: [part(link('1'), SplitProviderType.SPLITPRO)] };
    expect(sharedPicks(ROWS, parts)).toEqual([]);
  });
});

describe('linkCounts', () => {
  it('counts the choices and finds the next open row from the top', () => {
    const parts = {
      c: [part(null)],
      b: [part(link('1')), part(null, SplitProviderType.SPLITPRO)],
      a: [part({ action: 'local' })],
    };
    expect(linkCounts(ROWS, parts)).toEqual({
      total: 4,
      open: 2,
      link: 1,
      create: 0,
      local: 1,
      openOn: 'SplitPro and Splitwise',
      next: 'b',
    });
  });
});

describe('what is sent', () => {
  const links = {
    a: [{ provider_type: SplitProviderType.SPLITWISE, action: 'create' as const, seen: 's' }],
    b: [],
  };
  const extras = { splits: { a: draft('10') }, links };

  it('has the choice on its own row, in both imports', () => {
    const selected = new Set(['a', 'b']);
    const file = buildBulkRequest('acc', ROWS, {}, selected, extras).transactions;
    const bank = buildBankImport(ROWS, {}, selected, {}, extras).transactions;
    for (const rows of [file, bank]) {
      expect(rows.map((r) => r.split_links)).toEqual([links.a, undefined]);
    }
  });
});
