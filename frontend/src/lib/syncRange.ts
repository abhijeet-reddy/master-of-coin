/**
 * How far back a bank sync reaches. Every sync sends both ends of the range:
 * with only one end the bank picks its own default window.
 * Banks only share history older than 90 days for a few minutes after the
 * user connects, so routine syncs stop at 90 days.
 */
import type { BankSyncRequest } from '@/api/types/bankProvider';

export const SYNC_RANGE_DAYS = [30, 60, 90] as const;
export type SyncRangeDays = (typeof SYNC_RANGE_DAYS)[number];
export const DEFAULT_SYNC_RANGE: SyncRangeDays = 30;

const DAY_MS = 86_400_000;

export const syncRangeLabel = (days: number) => `Last ${days} days`;

export const isSyncRangeDays = (n: unknown): n is SyncRangeDays =>
  (SYNC_RANGE_DAYS as readonly unknown[]).includes(n);

/** The request for a sync covering the last `days` days, ending now. */
export function syncRange(
  days: number = DEFAULT_SYNC_RANGE,
  now: Date = new Date()
): Required<BankSyncRequest> {
  return {
    from_date: new Date(now.getTime() - days * DAY_MS).toISOString(),
    to_date: now.toISOString(),
  };
}

/**
 * The length in days of a past sync's range (from its job input), so a retry
 * reaches back as far as the original did. Falls back to the default.
 */
export function syncRangeDaysOf(input: Record<string, unknown> | null | undefined): number {
  const from = typeof input?.from_date === 'string' ? Date.parse(input.from_date) : NaN;
  const to = typeof input?.to_date === 'string' ? Date.parse(input.to_date) : NaN;
  const days = Math.round((to - from) / DAY_MS);
  return Number.isFinite(days) && days > 0 ? days : DEFAULT_SYNC_RANGE;
}
