/** The choices about a split on each provider: what to look for, and how to say it (#365). */
import type {
  MatchPerson,
  MatchReason,
  MatchSuggestion,
  Person,
  ProviderMatches,
  SplitLinkAction,
  SplitLinkInput,
  SplitMatchRow,
  SplitProviderType,
  Transaction,
} from '@/api/types';
import { providerLabel } from '@/features/people/lib/splitLink';
import { toNumber } from '@/lib/format';
import { effectiveAmount, planSubmit, type TxFormValues } from '../forms/transactionForm';
import { paymentShares } from '../forms/paymentForm';
import { splitFormSchema } from '../forms/splitForm';

/** What the user can pick. */
export type LinkChoice = Exclude<SplitLinkAction, { action: 'review' }>;

export enum LinkState {
  Checking = 'checking',
  Ready = 'ready',
  Down = 'down',
  /** It can't be sent, whatever is picked. The message says why. */
  Blocked = 'blocked',
}

/** The question about one provider, as it is on screen. */
export interface LinkPart {
  provider: SplitProviderType;
  state: LinkState;
  /** Set when it is ready. */
  now?: ProviderMatches;
  value: LinkChoice | null;
  /** The people who would see a new entry. */
  who: string;
}

/** A pick belongs to the answer it was made from, so a new answer drops it. */
export type LinkPicks = Partial<Record<SplitProviderType, { seen?: string; choice: LinkChoice }>>;

const names = new Intl.ListFormat('en', { style: 'long', type: 'conjunction' });
export const listNames = (list: readonly string[]) => names.format(list);

const DATE_RE = /^\d{4}-\d{2}-\d{2}$/;
const TIME_RE = /^\d{2}:\d{2}$/;

/** What to look for, or null while the form can't be saved as a split yet. */
export function matchRowOf(v: TxFormValues, editing?: Transaction): SplitMatchRow | null {
  if (!DATE_RE.test(v.date ?? '') || !TIME_RE.test(v.time ?? '')) return null;
  if (!(effectiveAmount(v, !!editing) > 0)) return null;
  const other = v.payer === 'other';
  const shares = v.payment ? paymentShares(v) : v.split_enabled ? v.splits : [];
  if (other ? !v.payer_person_id : !v.account_id || !shares.length) return null;
  if (!other && !splitFormSchema.safeParse({ ...v, splits: shares }).success) return null;

  const plan = planSubmit(v, editing);
  const row = {
    key: 'form',
    ...(editing ? { transaction_id: editing.id } : {}),
    title: plan.body.title,
    amount: plan.body.amount,
    date: plan.body.date,
  };
  if (!other) {
    const { account_id, splits } = plan.kind === 'createDebt' ? {} : plan.body;
    return { ...row, account_id, splits, ...(v.payment ? { is_payment: true } : {}) };
  }
  const debt = editing?.debt_metadata;
  const details = plan.kind === 'update' ? plan.metadata : undefined;
  return {
    ...row,
    paid_by_other: {
      payer_person_id: v.payer_person_id,
      currency: v.payer_currency,
      total_cost: details?.total_cost ?? (debt ? toNumber(debt.total_cost) : undefined),
      expense_participants:
        details?.expense_participants ?? debt?.expense_participants ?? undefined,
    },
  };
}

/** Everything about the row that changes the answer. The title only orders it. */
export const matchKey = (row: SplitMatchRow) => JSON.stringify({ ...row, title: '' });

/** The providers with somebody of this row on them, and who that is. */
export function peopleByProvider(
  row: SplitMatchRow,
  people: readonly Person[] | undefined
): Map<SplitProviderType, string[]> {
  const ids = row.paid_by_other
    ? [row.paid_by_other.payer_person_id]
    : (row.splits ?? []).map((s) => s.person_id);
  const out = new Map<SplitProviderType, string[]>();
  for (const id of ids) {
    const person = people?.find((p) => p.id === id);
    const provider = person?.split_config?.provider_type;
    if (person && provider) out.set(provider, [...(out.get(provider) ?? []), person.name]);
  }
  return out;
}

/** The providers this transaction was kept off when it was saved. */
export function keptLocal(
  tx: Transaction | undefined,
  people: readonly Person[] | undefined
): Set<SplitProviderType> {
  const kept = (tx?.splits ?? []).filter((s) => s.sync_skipped).map((s) => s.person_id);
  const on = (people ?? []).filter((p) => kept.includes(p.id));
  return new Set(on.flatMap((p) => p.split_config?.provider_type ?? []));
}

export interface PartInput {
  row: SplitMatchRow;
  people: readonly Person[] | undefined;
  /** Undefined while looking. */
  found: ProviderMatches[] | undefined;
  /** The look-up itself failed, so nothing is known about any provider. */
  failed: boolean;
  picks: LinkPicks;
  kept: ReadonlySet<SplitProviderType>;
}

/** The questions to ask. None for a provider the split is linked on or can't be sent to. */
export function linkParts({ row, people, found, failed, picks, kept }: PartInput): LinkPart[] {
  return [...peopleByProvider(row, people)].flatMap(([provider, on]): LinkPart[] => {
    const part = { provider, who: listNames(on), value: null };
    if (failed) return [{ ...part, state: LinkState.Down }];
    if (!found) return [{ ...part, state: LinkState.Checking }];
    const now = found.find((p) => p.provider_type === provider);
    if (now?.status === 'unreachable') return [{ ...part, state: LinkState.Down }];
    if (now?.status !== 'checked') return [];
    const pick = picks[provider];
    const value =
      pick && pick.seen === now.seen
        ? pick.choice
        : kept.has(provider)
          ? { action: 'local' as const }
          : now.preselected;
    return [{ ...part, state: LinkState.Ready, now, value }];
  });
}

/** Whether the user still has to pick something. */
export const isOpen = (part: LinkPart) => part.state === LinkState.Ready && !part.value;

/** What the save sends. A provider that is down is asked about later. */
export function linkInputs(parts: readonly LinkPart[]): SplitLinkInput[] {
  return parts.flatMap((part): SplitLinkInput[] => {
    if (part.state === LinkState.Down)
      // `seen` tells "could not look" from "chose to wait".
      return [{ provider_type: part.provider, action: 'review', seen: 'unreachable' }];
    if (!part.value) return [];
    return [{ provider_type: part.provider, ...part.value, seen: part.now?.seen }];
  });
}

export const chosenOf = (part: Pick<LinkPart, 'now' | 'value'>): MatchSuggestion | undefined => {
  const { value } = part;
  return value?.action === 'link'
    ? part.now?.suggestions.find((s) => s.expense_id === value.expense_id)
    : undefined;
};

/** The line beside Save: what saving does outside MOC. */
export function saveSummary(parts: readonly LinkPart[]): string {
  if (!parts.length) return '';
  if (parts.some((p) => p.state === LinkState.Checking)) return 'Looking for a match';
  const open = parts.filter(isOpen);
  if (open.length)
    return `Pick what to do on ${listNames(open.map((p) => providerLabel(p.provider)))}`;
  return parts
    .map((part) => {
      const provider = providerLabel(part.provider);
      if (part.state === LinkState.Down) return `Not sent to ${provider} yet`;
      if (part.value?.action === 'link')
        return `Links to ${chosenOf(part)?.title || 'Untitled'} on ${provider}`;
      if (part.value?.action === 'create') return `Adds a new entry on ${provider}`;
      return `Not sent to ${provider}`;
    })
    .join('. ');
}

export function choicesTitle(now: ProviderMatches): string {
  const provider = providerLabel(now.provider_type);
  const { length } = now.suggestions;
  const exact = now.suggestions.filter((s) => s.exact).length;
  if (!length)
    return now.not_compared ? `No match found on ${provider}` : `Nothing like it on ${provider}`;
  if (exact > 1) return `${exact} on ${provider} match exactly`;
  return length === 1 ? `Possible match on ${provider}` : `Possible matches on ${provider}`;
}

const days = (n: number) => `${n} ${n === 1 ? 'day' : 'days'}`;

/** One difference, in a few words. `money` formats an amount in the split's currency. */
export function reasonText(
  reason: MatchReason,
  expenseCurrency: string,
  money: (amount: number) => string
): string {
  switch (reason.kind) {
    case 'currency':
      return `In ${expenseCurrency}, about ${money(toNumber(reason.converted))}`;
    case 'amount': {
      const difference = toNumber(reason.difference);
      return `${money(Math.abs(difference))} ${difference < 0 ? 'less' : 'more'}`;
    }
    case 'direction':
      return 'Paid the other way';
    case 'people':
      return 'Other people on it';
    case 'shares':
      return 'Different shares';
    case 'date':
      return `${days(Math.abs(reason.days))} ${reason.days < 0 ? 'earlier' : 'later'}`;
  }
}

/** Who paid and who owes, from the user's side. */
export function whoLine(people: readonly MatchPerson[], money: (amount: number) => string): string {
  const you = people.find((p) => p.is_you);
  const others = people.filter((p) => !p.is_you);
  const payers = others.filter((p) => toNumber(p.paid) > 0);
  const youPaid = toNumber(you?.paid) > 0;
  const youOwe = toNumber(you?.owed);
  if (youPaid && !payers.length) {
    const owing = others.filter((p) => toNumber(p.owed) > 0);
    if (!owing.length) return 'You paid';
    const each = owing.map((p) => `${p.name} owes ${money(toNumber(p.owed))}`);
    return `You paid, ${listNames(each)}`;
  }
  const paid = listNames(payers.map((p) => p.name));
  if (youPaid) return `You and ${paid} paid`;
  const theirShares = payers.reduce((sum, p) => sum + toNumber(p.owed), 0);
  if (theirShares === 0 && payers.length === others.length) return `${paid} paid you`;
  return youOwe > 0 ? `${paid} paid, you owe ${money(youOwe)}` : `${paid} paid`;
}
