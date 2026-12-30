/** What a balance check says, in words. The server does the sums. */
import {
  BalanceReasonCause,
  BalanceReasonKind,
  type BalanceCheck,
  type BalanceReason,
  type CurrencyBalanceCheck,
} from '@/api/types';
import { toNumber } from '@/lib/format';
import { Tone } from '@/ui/types';
import { providerLabel } from './splitLink';

export const isZero = (amount: string | null | undefined) => toNumber(amount ?? 0) === 0;

/** Splits kept out of the sync on purpose are expected; everything else is worth a look. */
export function groupReasons(reasons: readonly BalanceReason[]) {
  const skipped = (r: BalanceReason) => r.cause === BalanceReasonCause.SyncSkipped;
  return {
    toCheck: reasons.filter((r) => !skipped(r)),
    skipped: reasons.filter(skipped),
  };
}

const CAUSE_LABEL: Record<BalanceReasonCause, string> = {
  [BalanceReasonCause.SyncSkipped]: 'Sync skipped',
  [BalanceReasonCause.SyncFailed]: 'Sync failed',
  [BalanceReasonCause.ExpenseDeleted]: 'Deleted there',
  [BalanceReasonCause.NotSynced]: 'Not synced',
  [BalanceReasonCause.NotRemoved]: 'Not removed there',
  [BalanceReasonCause.NotSplitWithThem]: 'Not split here',
  [BalanceReasonCause.DifferentCurrency]: 'Other currency',
};

export function reasonLabel(r: BalanceReason): { label: string; tone: Tone } {
  if (r.cause)
    return {
      label: CAUSE_LABEL[r.cause],
      tone: r.cause === BalanceReasonCause.SyncSkipped ? Tone.Neutral : Tone.Warn,
    };
  return {
    label: r.kind === BalanceReasonKind.OnlyOnProvider ? 'Only there' : 'Amounts differ',
    tone: Tone.Warn,
  };
}

/** Why it counts on one side only, when the label alone doesn't say enough. */
export function reasonNote(r: BalanceReason, provider: string): string | null {
  switch (r.cause) {
    case BalanceReasonCause.SyncFailed:
      return r.error ?? null;
    case BalanceReasonCause.NotRemoved:
      return `Deleted or no longer split here, but still on ${provider}.`;
    case BalanceReasonCause.NotSplitWithThem:
      return `The linked transaction here isn't split with them.`;
    default:
      return null;
  }
}

/** The transaction to open. One left on the provider may be in the trash, so it has no page. */
export const linkedTransaction = (r: BalanceReason) =>
  r.cause === BalanceReasonCause.NotRemoved ? undefined : r.transaction_id;

/** "They owe you", for the figure above it. */
export function owedText(amount: string | null): string {
  const n = toNumber(amount ?? 0);
  return n > 0 ? 'they owe you' : n < 0 ? 'you owe them' : 'settled';
}

/** The currencies that don't agree. */
export const differing = (check: BalanceCheck): CurrencyBalanceCheck[] =>
  check.currencies.filter((c) => c.difference !== null && !isZero(c.difference));

/** One line for the people list. `money` formats an amount without its sign. */
export function checkSummary(
  check: BalanceCheck,
  money: (amount: string, currency: string) => string
): { text: string; tone: Tone } {
  const provider = providerLabel(check.provider_type);
  if (check.matches === null)
    return { text: `${provider} balance not available`, tone: Tone.Neutral };
  if (check.matches) return { text: `Matches ${provider}`, tone: Tone.Neutral };
  const by = differing(check).map((c) => money(c.difference ?? '0', c.currency));
  return { text: `Differs from ${provider} by ${by.join(' and ')}`, tone: Tone.Warn };
}
