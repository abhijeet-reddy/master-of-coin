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

/** Every item of a report, in the order of its groups. */
export function driftEntries(r: DriftReport): DriftEntry[] {
  return [
    ...r.drifted.map((item) => ({
      group: DriftGroup.Drifted as const,
      item,
      id: item.transaction_id,
      title: item.transaction_title,
      ref: { transaction_id: item.transaction_id },
      ignored: !!item.ignored,
    })),
    ...r.missing_on_external.map((item) => ({
      group: DriftGroup.MissingExternal as const,
      item,
      id: item.transaction_id,
      title: item.transaction_title,
      ref: { transaction_id: item.transaction_id },
      ignored: !!item.ignored,
    })),
    ...r.missing_on_local.map((item) => ({
      group: DriftGroup.MissingLocal as const,
      item,
      // Two providers can use the same expense id.
      id: `${item.provider_type ?? ''}:${item.external_expense_id}`,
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
  /** Undefined when the person only exists on the provider. */
  localOwed?: string;
  /** Undefined when the person only exists locally. */
  externalOwed?: string;
  isDifferent: boolean;
}

/** Absolute value to 2 decimals, so -12.5 and 12.50 compare equal. */
export function normalizeAmount(amount: string): string {
  const n = parseFloat(amount);
  return Number.isNaN(n) ? amount : Math.abs(n).toFixed(2);
}

/** Pair local and provider splits by external user id; provider-only people come last. */
export function buildSplitDiffs(item: DriftedItem): SplitDiff[] {
  const byUser = new Map<string, ExternalSplitInfo>(
    item.external_splits.map((e) => [e.external_user_id, e])
  );
  const seen = new Set<string>();
  const diffs: SplitDiff[] = item.local_splits.map((local) => {
    seen.add(local.external_user_id);
    const ext = byUser.get(local.external_user_id);
    return {
      name: local.person_name,
      localOwed: local.owed_share,
      externalOwed: ext?.owed_share,
      isDifferent: !ext || normalizeAmount(local.owed_share) !== normalizeAmount(ext.owed_share),
    };
  });
  for (const ext of item.external_splits) {
    if (seen.has(ext.external_user_id)) continue;
    diffs.push({
      name: `${ext.first_name} ${ext.last_name}`.trim(),
      externalOwed: ext.owed_share,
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

/** Local stores expenses as negative, the provider as positive: compare absolute values. */
export function compareTotals(item: DriftedItem): TotalComparison {
  const localTotal = normalizeAmount(item.local_amount);
  const externalTotal = normalizeAmount(item.external_cost);
  return { isDifferent: localTotal !== externalTotal, localTotal, externalTotal };
}

export const hasSyncable = (r: DriftReport): boolean =>
  r.drifted.length + r.missing_on_external.length + r.missing_on_local.length > 0;

const PROVIDERS: Record<string, string> = { splitwise: 'Splitwise', splitpro: 'SplitPro' };

/** Display name of a split provider; "the provider" when the report did not say. */
export const providerName = (p?: string | null): string =>
  p ? (PROVIDERS[p.toLowerCase()] ?? p) : 'the provider';
