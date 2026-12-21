import { describe, expect, it } from 'vitest';
import {
  DEFAULT_SYNC_RANGE,
  isSyncRangeDays,
  SYNC_RANGE_DAYS,
  syncRange,
  syncRangeDaysOf,
  syncRangeLabel,
} from '@/lib/syncRange';

const NOW = new Date('2026-12-21T09:30:00.000Z');

describe('syncRange', () => {
  it('offers 30, 60 and 90 days, defaulting to 30', () => {
    expect(SYNC_RANGE_DAYS).toEqual([30, 60, 90]);
    expect(DEFAULT_SYNC_RANGE).toBe(30);
    expect(syncRangeLabel(60)).toBe('Last 60 days');
    expect(isSyncRangeDays(90)).toBe(true);
    expect(isSyncRangeDays(120)).toBe(false);
    expect(isSyncRangeDays('30')).toBe(false);
  });

  it('always sends both ends of the range, ending now', () => {
    expect(syncRange(90, NOW)).toEqual({
      from_date: '2026-09-22T09:30:00.000Z',
      to_date: '2026-12-21T09:30:00.000Z',
    });
    const def = syncRange(undefined, NOW);
    expect(def.to_date).toBe(NOW.toISOString());
    expect(def.from_date).toBe('2026-11-21T09:30:00.000Z');
  });

  it('works out how far back a past sync reached, for retries', () => {
    expect(syncRangeDaysOf(syncRange(60, NOW))).toBe(60);
    expect(syncRangeDaysOf({ bank_provider_id: 'b1', ...syncRange(90, NOW) })).toBe(90);
    // Jobs from before ranges were sent fall back to the default.
    expect(syncRangeDaysOf({ bank_provider_id: 'b1', from_date: null, to_date: null })).toBe(30);
    expect(syncRangeDaysOf(undefined)).toBe(30);
    expect(syncRangeDaysOf({ from_date: 'garbage', to_date: NOW.toISOString() })).toBe(30);
  });
});
