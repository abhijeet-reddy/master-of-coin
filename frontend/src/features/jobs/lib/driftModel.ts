/** Pure helpers for a drift report: its items, split differences and totals. */
import type {
  DriftedItem,
  DriftItemRef,
  DriftReport,
  ExternalSplitInfo,
  MissingOnExternal,
  MissingOnLocal,
} from '@/api/types';

export enum DriftGroup {
  Drifted = 'drifted',
  MissingExternal = 'missing-external',
  MissingLocal = 'missing-local',
}

export const DRIFT_GROUP_LABEL: Record<DriftGroup, string> = {
  [DriftGroup.Drifted]: 'Drifted',
  [DriftGroup.MissingExternal]: 'Missing on provider',
  [DriftGroup.MissingLocal]: 'Missing locally',
};

/** One row of a report, whichever group it is in. */
export type DriftEntry = {
  /** Unique within the report. */
  id: string;
  title: string;
  ref: DriftItemRef;
  ignored: boolean;
} & (
  | { group: DriftGroup.Drifted; item: DriftedItem }
  | { group: DriftGroup.MissingExternal; item: MissingOnExternal }
  | { group: DriftGroup.MissingLocal; item: MissingOnLocal }
);

type TransactionItem = DriftedItem | MissingOnExternal;

/** Unique within a report: a transaction can have an item for each provider it is split on. */
export const transactionKey = (i: TransactionItem): string =>
  `${i.transaction_id}:${i.provider_type ?? ''}`;

/** Unique within a report: two providers can use the same expense id. */
export const expenseKey = (i: MissingOnLocal): string =>
  `${i.provider_type ?? ''}:${i.external_expense_id}`;

/** Names a report's transactions, with the provider for one that is listed more than once. */
export function transactionNames(r: DriftReport): (i: TransactionItem) => string {
  const listed = new Map<string, number>();
  for (const { transaction_id: id } of [...r.drifted, ...r.missing_on_external])
    listed.set(id, (listed.get(id) ?? 0) + 1);
  return (i) =>
    (listed.get(i.transaction_id) ?? 0) > 1
      ? `${i.transaction_title} (${providerName(i.provider_type)})`
      : i.transaction_title;
}

/** Every item of a report, in the order of its groups. */
export function driftEntries(r: DriftReport): DriftEntry[] {
  const nameOf = transactionNames(r);
  return [
    ...r.drifted.map((item) => ({
      group: DriftGroup.Drifted as const,
      item,
      id: transactionKey(item),
      title: nameOf(item),
      ref: { transaction_id: item.transaction_id, provider_type: item.provider_type },
      ignored: !!item.ignored,
    })),
    ...r.missing_on_external.map((item) => ({
      group: DriftGroup.MissingExternal as const,
      item,
      id: transactionKey(item),
      title: nameOf(item),
      ref: { transaction_id: item.transaction_id, provider_type: item.provider_type },
      ignored: !!item.ignored,
    })),
    ...r.missing_on_local.map((item) => ({
      group: DriftGroup.MissingLocal as const,
      item,
      id: expenseKey(item),
      title: item.description,
      ref: { external_expense_id: item.external_expense_id, provider_type: item.provider_type },
      ignored: !!item.ignored,
    })),
  ];
}

/** The report without what the user ignores: what there is left to sync. */
export const openReport = (r: DriftReport): DriftReport => ({
  ...r,
  drifted: r.drifted.filter((i) => !i.ignored),
  missing_on_external: r.missing_on_external.filter((i) => !i.ignored),
  missing_on_local: r.missing_on_local.filter((i) => !i.ignored),
});

export interface SplitDiff {
  name: string;
  /** What they paid and owe here. Undefined when they only exist on the provider. */
  local?: string;
  /** The same on the provider. Undefined when they only exist locally. */
  external?: string;
  isDifferent: boolean;
}

/** Absolute value to 2 decimals, so -12.5 and 12.50 compare equal. */
export function normalizeAmount(amount: string): string {
  const n = parseFloat(amount);
  return Number.isNaN(n) ? amount : Math.abs(n).toFixed(2);
}

/** "owes 50.00", "paid 100.00", or both for someone who paid and shares the cost. */
export function shareText(
  share: { owed_share: string; paid_share?: string },
  owes: 'owes' | 'owe' = 'owes'
): string {
  const owed = normalizeAmount(share.owed_share);
  // An older report does not say who paid.
  if (share.paid_share === undefined) return owed;
  const paid = normalizeAmount(share.paid_share);
  const parts = [
    ...(Number(paid) ? [`paid ${paid}`] : []),
    ...(Number(owed) ? [`${owes} ${owed}`] : []),
  ];
  return parts.join(' and ') || 'nothing';
}

/** Pair both sides by external user id: people here, then the user, then provider-only people. */
export function buildSplitDiffs(item: DriftedItem): SplitDiff[] {
  const byUser = new Map<string, ExternalSplitInfo>(
    item.external_splits.map((e) => [e.external_user_id, e])
  );
  const seen = new Set<string>();
  const own = item.own_share;
  // A "paid by others" expense lists the user among its people too, by name.
  const people = item.local_splits.filter((s) => s.external_user_id !== own?.external_user_id);
  const diffs: SplitDiff[] = people.map((local) => {
    seen.add(local.external_user_id);
    const ext = byUser.get(local.external_user_id);
    const here = shareText(local);
    const there =
      ext && shareText(local.paid_share === undefined ? { owed_share: ext.owed_share } : ext);
    return { name: local.person_name, local: here, external: there, isDifferent: here !== there };
  });
  if (own) {
    seen.add(own.external_user_id);
    const ext = byUser.get(own.external_user_id);
    const here = shareText(own, 'owe');
    const there = ext && shareText(ext, 'owe');
    diffs.push({ name: 'You', local: here, external: there, isDifferent: here !== there });
  }
  for (const ext of item.external_splits) {
    if (seen.has(ext.external_user_id)) continue;
    diffs.push({
      name: `${ext.first_name} ${ext.last_name}`.trim(),
      external: shareText(ext),
      isDifferent: true,
    });
  }
  return diffs;
}

export const changedSplitDiffs = (item: DriftedItem): SplitDiff[] =>
  buildSplitDiffs(item).filter((d) => d.isDifferent);

export interface TotalComparison {
  isDifferent: boolean;
  localTotal: string;
  externalTotal: string;
}

/**
 * Local stores expenses as negative, the provider as positive: compare absolute values.
 * Currencies are only named when they differ.
 */
export function compareTotals(item: DriftedItem): TotalComparison {
  let localTotal = normalizeAmount(item.local_total ?? item.local_amount);
  let externalTotal = normalizeAmount(item.external_cost);
  const { local_currency: here, external_currency: there } = item;
  if (here && there && here !== there) {
    localTotal += ` ${here}`;
    externalTotal += ` ${there}`;
  }
  return { isDifferent: localTotal !== externalTotal, localTotal, externalTotal };
}

/** "Split with Ann, Bo", or "Paid by Ann" for money they paid the user or for the user. */
export function splitsText(splits: MissingOnExternal['splits']): string {
  const names = splits.map((s) => s.person_name).join(', ');
  const theyPaid = splits.every((s) => Number(s.paid_share ?? 0) > 0);
  return `${theyPaid ? 'Paid by' : 'Split with'} ${names}`;
}

/** "With Ann Lee, Bo": the others on an expense, or nothing when the user is alone on it. */
export function withText(item: MissingOnLocal): string | undefined {
  const names = item.users
    .filter((u) => u.external_user_id !== item.own_external_user_id)
    .map((u) => `${u.first_name} ${u.last_name}`.trim());
  return names.length ? `With ${names.join(', ')}` : undefined;
}

export const hasSyncable = (r: DriftReport): boolean =>
  r.drifted.length + r.missing_on_external.length + r.missing_on_local.length > 0;

const PROVIDERS: Record<string, string> = { splitwise: 'Splitwise', splitpro: 'SplitPro' };

/** Display name of a split provider; "the provider" when the report did not say. */
export const providerName = (p?: string | null): string =>
  p ? (PROVIDERS[p.toLowerCase()] ?? p) : 'the provider';
