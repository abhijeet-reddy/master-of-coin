/**
 * Pure view model for the ledger: rows enriched with account and category,
 * grouped by LOCAL calendar day, each day with a subtotal in the currency on
 * show (the user's default, or the one picked in the header).
 */
import type { Account, Category, Person, Transaction, TransactionSplit } from '@/api/types';
import { toNumber } from '@/lib/format';
import { convert, sumConverted, type RateTable } from '@/lib/fx';
import { txAccountName } from '@/lib/txAccountName';
import { txCurrency, type TxCurrencySource } from '@/lib/txCurrency';
import { localDay } from './datetime';
import { categoryText, countedAmount, needsCategory } from './parts';

/** Money between the user and other people, in words (#364). */
export interface PaymentView {
  into: boolean;
  /** Who sent or received it; null when that was not recorded. */
  person: string | null;
  /** Whose balances it settled, when that isn't simply the person's own. */
  settles: string[] | null;
}

export interface LedgerRow {
  tx: Transaction;
  amount: number;
  /** The transaction's currency; the default currency when it is not known. */
  currency: string;
  /** In the default currency; null when native is already the default or no rate exists. */
  converted: number | null;
  accountName: string;
  /** Of a divided transaction, the category of its largest part. */
  category: Category | null;
  /** The category, or those of the parts, in words; null when uncategorised. */
  categoryText: string | null;
  /** It, or a part of it, still needs a category (#369). Never true of a transfer. */
  uncategorised: boolean;
  /** What it adds to the totals of its list, when that is not the whole amount (#348). */
  counted: number | null;
  /** Null for a payment, which nobody shared. */
  split: { name: string; count: number; othersTotal: number } | null;
  payment: PaymentView | null;
  transfer: { direction: 'to' | 'from'; account: string } | null;
  paidBy: string | null;
  hasNote: boolean;
}

export interface DayGroup {
  /** Local `YYYY-MM-DD`. */
  day: string;
  rows: LedgerRow[];
  /** Sum of the day in the default currency (rows without a rate are left out). */
  subtotal: number;
  /** Currencies with no rate, so the subtotal can say it is partial. */
  missing: string[];
}

export interface LedgerContext {
  accounts: ReadonlyMap<string, Account>;
  categories: ReadonlyMap<string, Category>;
  /** The currency on show, which totals are in. */
  base: string;
  /** What to call a row's currency when its account is unknown; `base` when left out. */
  unknown?: string;
  rates: RateTable | null;
  /** Split rows from the API carry only `person_id`; names come from here. */
  people?: ReadonlyMap<string, Person>;
}

export const byId = <T extends { id: string }>(items: readonly T[] | undefined): Map<string, T> =>
  new Map((items ?? []).map((i) => [i.id, i]));

/** A split's person name: the API's own field when present, else the people list. */
export function splitPersonName(
  split: Pick<TransactionSplit, 'person_id' | 'person_name'>,
  people: ReadonlyMap<string, Pick<Person, 'name'>> | undefined
): string {
  return split.person_name ?? people?.get(split.person_id)?.name ?? 'Someone';
}

/** The row's currency, falling back to the default when its account is unknown. */
export const rowCurrency = (
  tx: TxCurrencySource,
  ctx: {
    accounts: ReadonlyMap<string, Pick<Account, 'currency'>>;
    base: string;
    unknown?: string;
  }
): string => txCurrency(tx, (id) => ctx.accounts.get(id)?.currency) ?? ctx.unknown ?? ctx.base;

/** An ordinary transaction can become a payment, or one side of a transfer. */
export const canChangeKind = (
  tx: Pick<Transaction, 'transfer_info' | 'debt_metadata' | 'parts' | 'payment'>
): boolean => !tx.payment && !tx.transfer_info && !tx.debt_metadata && !tx.parts?.length;

export function paymentView(
  tx: Pick<Transaction, 'amount' | 'splits' | 'payment'>,
  people: ReadonlyMap<string, Pick<Person, 'name'>> | undefined
): PaymentView | null {
  if (!tx.payment) return null;
  const splits = tx.splits ?? [];
  const from = tx.payment.person_id;
  const own = splits.length === 1 && splits[0].person_id === from;
  return {
    into: toNumber(tx.amount) > 0,
    person: from && splitPersonName({ person_id: from }, people),
    settles: own ? null : splits.map((s) => splitPersonName(s, people)),
  };
}

export function ledgerRow(tx: Transaction, ctx: LedgerContext): LedgerRow {
  const account = ctx.accounts.get(tx.account_id);
  const currency = rowCurrency(tx, ctx);
  const amount = toNumber(tx.amount);
  const splits = tx.splits ?? [];
  const counted = toNumber(countedAmount(tx));
  return {
    tx,
    amount,
    currency,
    converted: currency === ctx.base ? null : convert(amount, currency, ctx.base, ctx.rates),
    accountName: txAccountName(tx, account),
    category: tx.category_id ? (ctx.categories.get(tx.category_id) ?? null) : null,
    categoryText: categoryText(tx, ctx.categories),
    uncategorised: needsCategory(tx),
    counted: counted === amount ? null : counted,
    payment: paymentView(tx, ctx.people),
    split:
      splits.length && !tx.payment
        ? {
            name: splitPersonName(splits[0], ctx.people),
            count: splits.length,
            othersTotal: splits.reduce((s, x) => s + Math.abs(toNumber(x.amount)), 0),
          }
        : null,
    transfer: tx.transfer_info
      ? { direction: amount < 0 ? 'to' : 'from', account: tx.transfer_info.linked_account_name }
      : null,
    paidBy: tx.debt_metadata?.payer_person_name ?? null,
    hasNote: !!tx.notes?.trim(),
  };
}

/** Group in server order (newest first); days keep first-seen order. */
export function groupByDay(txs: readonly Transaction[], ctx: LedgerContext): DayGroup[] {
  const groups = new Map<string, LedgerRow[]>();
  for (const tx of txs) {
    const day = localDay(tx.date);
    const list = groups.get(day) ?? [];
    list.push(ledgerRow(tx, ctx));
    groups.set(day, list);
  }
  return [...groups.entries()].map(([day, rows]) => {
    const { total, missing } = sumConverted(
      rows.map((r) => ({ amount: r.counted ?? r.amount, currency: r.currency })),
      ctx.base,
      ctx.rates
    );
    return { day, rows, subtotal: round2(total), missing };
  });
}

export const round2 = (n: number) => Math.round(n * 100) / 100;

/** Your share of a split: the absolute amount less everyone else's shares, floored at 0. */
export function userShare(amount: number, splitAmounts: readonly (string | number)[]): number {
  const others = splitAmounts.reduce<number>((s, a) => s + Math.abs(toNumber(a)), 0);
  return round2(Math.max(Math.abs(amount) - others, 0));
}

export interface SplitLines {
  /** The user's part of the money; null when none of it is theirs. */
  own: { label: string; amount: number } | null;
  others: { id: string; label: string; amount: number }[];
  /** What the lines add up to; null when they don't: a share and the debt for it are one sum. */
  total: number | null;
  /** How many people the total is divided between. */
  people: number;
}

/**
 * A transaction's split in words (#380). Someone else paid: the split's sign says who owes
 * whom. The user paid: the others owe their part. Money that came in was paid back.
 */
export function splitLines(
  tx: Pick<Transaction, 'amount' | 'splits' | 'debt_metadata' | 'payment'>,
  people: LedgerContext['people']
): SplitLines | null {
  const splits = tx.splits ?? [];
  if (!splits.length) return null;
  const amount = toNumber(tx.amount);
  const size = round2(Math.abs(amount));
  const others = (label: (name: string, split: number) => string) =>
    splits.map((s) => ({
      id: s.id,
      label: label(splitPersonName(s, people), toNumber(s.amount)),
      amount: Math.abs(toNumber(s.amount)),
    }));

  if (tx.debt_metadata) {
    // What is owed is the share less the part the user paid, so the two can differ (#374).
    return {
      own: { label: 'Your share', amount: size },
      others: others((name, split) => (split > 0 ? `${name} owes you` : `You owe ${name}`)),
      total: null,
      people: splits.length + 1,
    };
  }
  if (tx.payment)
    return { own: null, others: others((name) => name), total: size, people: splits.length };
  const rest = userShare(
    amount,
    splits.map((s) => s.amount)
  );
  if (amount > 0) {
    const own = rest > 0 ? { label: 'The rest is yours', amount: rest } : null;
    return {
      own,
      others: others((name) => `${name} paid you back`),
      total: size,
      people: splits.length + (own ? 1 : 0),
    };
  }
  return {
    own: { label: 'You', amount: rest },
    others: others((name) => `${name} owes you`),
    total: size,
    people: splits.length + 1,
  };
}

/**
 * Split `total` equally between the user and `people` others, in cents.
 * Returns the others' shares; remainder pennies go to the others in order
 * (deterministic, unlike v1's random assignment), so the user never pays more
 * than an equal share.
 */
export const equalSplits = (total: number, people: number): string[] =>
  dealCents(total, people, people + 1);

/**
 * Equal parts of a repayment. All of it came from these people, so nothing is left for the
 * user: one person paid back the whole amount.
 */
export const equalRepayments = (total: number, people: number): string[] =>
  dealCents(total, people, people);

/** The first `people` of `ways` equal parts, spare pennies going to the first ones. */
function dealCents(total: number, people: number, ways: number): string[] {
  if (people <= 0) return [];
  if (!(total > 0)) return Array.from({ length: people }, () => '0.00');
  const cents = Math.round(total * 100);
  const each = Math.floor(cents / ways);
  let rest = cents - each * ways;
  return Array.from({ length: people }, () => {
    const extra = rest > 0 ? 1 : 0;
    rest -= extra;
    return ((each + extra) / 100).toFixed(2);
  });
}

/**
 * Equal shares for a SAVED GROUP's members, in integer cents. The payer is a member too,
 * so a 4-member group splits five ways.
 *
 * ⛔ THIS DUPLICATES `equal_member_shares` IN THE RUST BACKEND, BY DECISION.
 *
 * It was deleted on 2026-12-08 under the instruction that all calculation happens on the
 * backend and the UI only views it. The owner reversed that on 2026-12-12: the frontend
 * calculates and the backend validates. The duplication is a cost he is choosing, recorded
 * in `DECISION-splits-frontend-calculates-2026-12-12.md`, and the thing that keeps the two
 * implementations honest is the shared test vector asserted by both suites.
 *
 * ⛔ DO NOT "SIMPLIFY" THE CONDITIONAL ON `each`. Members take the ceiling so the payer
 * keeps the smallest share — the owner's rule is that the person who logs the transaction
 * pays the least. But the bare ceiling overcharges the members when the remainder is small
 * relative to the group, and the payer's remainder goes NEGATIVE: 84 measured cases, worst
 * being 1 cent across 8 members giving the payer -0.07.
 *
 * ⛔ AND DO NOT REUSE `equalSplits` ABOVE. It is a different rule: it hands the remainder
 * pennies to the members one at a time, so their shares differ by a cent and the USER keeps
 * the floor. On 100.01 with 3 members it returns 25.01/25.00/25.00 with the user on 25.00,
 * where this returns 25.01/25.01/25.01 with the payer on 24.98.
 *
 * Integer arithmetic throughout, with ONE conversion to cents. `total` is a positive
 * magnitude — the sign lives on the transaction, never here — which matters because
 * `Math.round` is half-toward-positive-infinity and would disagree with Postgres
 * `numeric`'s half-away-from-zero on a negative input.
 */
export function equalGroupShares(total: number, members: number): string[] {
  if (members <= 0) return [];
  if (!(total > 0)) return Array.from({ length: members }, () => '0.00');

  const cents = Math.round(total * 100);
  const ways = members + 1;
  const ceilEach = Math.floor(cents / ways) + (cents % ways > 0 ? 1 : 0);
  const each = members * ceilEach <= cents ? ceilEach : Math.floor(cents / ways);

  return Array.from({ length: members }, () => (each / 100).toFixed(2));
}

/**
 * What the payer keeps: the remainder after the members' shares. Displayed, never stored —
 * the backend has no payer row and computes the same remainder at push time.
 */
export function payerShare(total: number, members: number): string {
  if (!(total > 0)) return '0.00';
  const cents = Math.round(total * 100);
  const shares = equalGroupShares(total, members);
  const taken = shares.reduce((sum, s) => sum + Math.round(Number(s) * 100), 0);
  return ((cents - taken) / 100).toFixed(2);
}

/**
 * What a transfer lost on the way: sent minus arrived, so the answer is the same from either leg.
 * Negative when more arrived than was sent; null when the legs match to the cent.
 */
export function transferDelta(own: string, linked: string): number | null {
  const [sent, arrived] = toNumber(own) < 0 ? [own, linked] : [linked, own];
  const d = round2(Math.abs(toNumber(sent)) - Math.abs(toNumber(arrived)));
  return Math.abs(d) >= 0.005 ? d : null;
}

interface TransferLeg {
  amount: string;
  /** Undefined when the leg's account is not known. */
  currency: string | undefined;
}

/**
 * Whether a transfer's other leg says anything the transaction itself does not. Null when both
 * legs are the same money. `delta` compares the amounts, so it is only set when the legs share a
 * currency: two currencies always differ, and that is not money lost or gained.
 */
export function otherLeg(own: TransferLeg, linked: TransferLeg): { delta: number | null } | null {
  if (!own.currency || own.currency !== linked.currency) return { delta: null };
  const delta = transferDelta(own.amount, linked.amount);
  return delta === null ? null : { delta };
}

export interface AccountFlows {
  in: number;
  /** Negative (or zero). */
  out: number;
  net: number;
  count: number;
}

/** Money in and out across rows of ONE account, in that account's currency. */
export function accountFlows(
  rows: readonly Pick<Transaction, 'amount' | 'matched'>[]
): AccountFlows {
  let inflow = 0;
  let outflow = 0;
  for (const r of rows) {
    const n = toNumber(countedAmount(r));
    if (!Number.isFinite(n)) continue;
    if (n > 0) inflow += n;
    else outflow += n;
  }
  return { in: inflow, out: outflow, net: inflow + outflow, count: rows.length };
}

export interface ScopedFlows extends AccountFlows {
  /** Currencies with no rate; their rows are left out of the totals. */
  missing: string[];
}

/**
 * Money in and out across rows from any accounts, converted into the default currency. Rows
 * whose currency has no rate are left out and their currency listed in `missing`.
 */
export function scopedFlows(
  rows: readonly (Pick<Transaction, 'amount' | 'matched'> & TxCurrencySource)[],
  ctx: Pick<LedgerContext, 'accounts' | 'base' | 'unknown' | 'rates'>
): ScopedFlows {
  let inflow = 0;
  let outflow = 0;
  const missing = new Set<string>();
  for (const r of rows) {
    const currency = rowCurrency(r, ctx);
    const n = convert(countedAmount(r), currency, ctx.base, ctx.rates);
    if (n === null || !Number.isFinite(n)) {
      missing.add(currency);
      continue;
    }
    if (n > 0) inflow += n;
    else outflow += n;
  }
  return {
    in: round2(inflow),
    out: round2(outflow),
    net: round2(inflow + outflow),
    count: rows.length,
    missing: [...missing].sort(),
  };
}
