/** Vesting schedule forms: pure checks and request builders. */
import type { Vest, VestAnswer, VestRequest } from '@/api/types';
import { toDate, toIsoDate } from '@/lib/format';
import { CASH_ERROR, isCash, isPositiveUnits, UNITS_ERROR } from './holdingForm';

export enum VestChoice {
  Received = 'received',
  NotYet = 'not-yet',
  NotVested = 'not-vested',
}

export interface VestAnswerValues {
  choice: VestChoice;
  units: string;
  /** Blank keeps the recorded cash. */
  cash: string;
  askAgainOn: string;
}

export function vestAnswerErrors(
  v: VestAnswerValues,
  due: string,
  today: string
): Partial<Record<keyof VestAnswerValues, string>> {
  if (v.choice === VestChoice.NotYet)
    return v.askAgainOn > today ? {} : { askAgainOn: 'Choose a later day' };
  if (v.choice === VestChoice.NotVested) return {};
  const units = !v.units.trim()
    ? 'Enter the number of units you received'
    : Number(v.units) === 0
      ? "Enter more than 0, or choose Didn't vest"
      : !isPositiveUnits(v.units)
        ? UNITS_ERROR
        : Number(v.units) > Number(due)
          ? `Only ${due} were due. Add any others with Change units.`
          : undefined;
  return {
    ...(units ? { units } : {}),
    ...(v.cash.trim() && !isCash(v.cash) ? { cash: CASH_ERROR } : {}),
  };
}

export function vestAnswerRequest(v: VestAnswerValues): VestAnswer {
  switch (v.choice) {
    case VestChoice.Received:
      return {
        answer: 'RECEIVED',
        units: v.units.trim(),
        ...(v.cash.trim() ? { cash: v.cash.trim() } : {}),
      };
    case VestChoice.NotYet:
      return { answer: 'NOT_YET', ask_again_on: v.askAgainOn };
    case VestChoice.NotVested:
      return { answer: 'NOT_VESTED' };
  }
}

/** The same day of the month `months` later, or that month's last day. */
export function monthsLater(day: string, months: number): string {
  const d = toDate(day) ?? new Date();
  const last = new Date(d.getFullYear(), d.getMonth() + months + 1, 0).getDate();
  return toIsoDate(new Date(d.getFullYear(), d.getMonth() + months, Math.min(d.getDate(), last)));
}

export function daysLater(day: string, days: number): string {
  const d = toDate(day) ?? new Date();
  return toIsoDate(new Date(d.getFullYear(), d.getMonth(), d.getDate() + days));
}

export interface ScheduleRow {
  /** Stable while editing. */
  key: string;
  id?: string;
  day: string;
  units: string;
  grant: string;
}

export const scheduleRows = (vests: Vest[]): ScheduleRow[] =>
  vests.map((v) => ({
    key: v.id,
    id: v.id,
    day: v.day,
    units: v.units,
    grant: v.grant_name ?? '',
  }));

/** One more row, a step after the last one, with the same units and grant. */
export function nextRow(rows: ScheduleRow[], months: number, today: string): ScheduleRow {
  const last = rows.at(-1);
  // Two rows can be added within a millisecond, so count too.
  const key = `new-${rows.length}-${Date.now()}`;
  return last
    ? { key, day: monthsLater(last.day, months), units: last.units, grant: last.grant }
    : { key, day: monthsLater(today, months), units: '', grant: '' };
}

export const rowIsComplete = (r: ScheduleRow) => isPositiveUnits(r.units);

export const scheduleRequest = (rows: ScheduleRow[]): VestRequest[] =>
  rows.map((r) => ({
    ...(r.id ? { id: r.id } : {}),
    day: r.day,
    units: r.units.trim(),
    ...(r.grant.trim() ? { grant_name: r.grant.trim() } : {}),
  }));

/** Adds decimal strings without floating point dust in what is shown. */
export const sumUnits = (units: readonly string[]) =>
  Number(units.reduce((sum, u) => sum + (Number(u) || 0), 0).toFixed(10));
