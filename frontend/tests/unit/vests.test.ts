import { describe, expect, it } from 'vitest';
import {
  daysLater,
  monthsLater,
  nextRow,
  rowIsComplete,
  scheduleRequest,
  scheduleRows,
  sumUnits,
  vestAnswerErrors,
  vestAnswerRequest,
  VestChoice,
  type VestAnswerValues,
} from '@/features/accounts/forms/vestForm';

const TODAY = '2026-12-31';
const received: VestAnswerValues = {
  choice: VestChoice.Received,
  units: '11',
  cash: '',
  askAgainOn: '2027-01-07',
};
const errors = (v: Partial<VestAnswerValues>) =>
  vestAnswerErrors({ ...received, ...v }, '20', TODAY);

describe('answering a vest (#379)', () => {
  it('takes what arrived, up to what was due', () => {
    expect(errors({})).toEqual({});
    expect(errors({ units: '20' })).toEqual({});
    for (const units of ['', '0', '-1', 'ten', '20.5'])
      expect(errors({ units })).toHaveProperty('units');
    expect(errors({ units: '20.5' }).units).toContain('Only 20 were due');
  });

  it('checks the cash only when it is given, and sends it as the new total', () => {
    expect(errors({ cash: '1.005' })).toHaveProperty('cash');
    expect(errors({ cash: '40.00' })).toEqual({});
    expect(vestAnswerRequest(received)).toEqual({ answer: 'RECEIVED', units: '11' });
    expect(vestAnswerRequest({ ...received, cash: ' 40.00 ' })).toEqual({
      answer: 'RECEIVED',
      units: '11',
      cash: '40.00',
    });
  });

  it('sends no units with the other two answers', () => {
    const notYet = { ...received, choice: VestChoice.NotYet };
    expect(vestAnswerErrors({ ...notYet, askAgainOn: TODAY }, '20', TODAY)).toHaveProperty(
      'askAgainOn'
    );
    expect(vestAnswerRequest(notYet)).toEqual({ answer: 'NOT_YET', ask_again_on: '2027-01-07' });
    const never = { ...received, units: '', choice: VestChoice.NotVested };
    expect(vestAnswerErrors(never, '20', TODAY)).toEqual({});
    expect(vestAnswerRequest(never)).toEqual({ answer: 'NOT_VESTED' });
  });
});

describe('planning vests (#379)', () => {
  it('steps by months and stays inside short ones', () => {
    expect(monthsLater('2026-11-30', 3)).toBe('2027-02-28');
    expect(monthsLater('2026-12-15', 12)).toBe('2027-12-15');
    expect(daysLater(TODAY, 7)).toBe('2027-01-07');
  });

  it('repeats the units and grant of the last date', () => {
    const first = nextRow([], 3, TODAY);
    expect(first).toMatchObject({ day: '2027-03-31', units: '', grant: '' });
    expect(rowIsComplete(first)).toBe(false);
    const second = nextRow([{ ...first, units: '20', grant: 'Grant 2025' }], 3, TODAY);
    expect(second).toMatchObject({ day: '2027-06-30', units: '20', grant: 'Grant 2025' });
    expect(second.key).not.toBe(first.key);
  });

  it('keeps the id of a vest it edits, and sends none for a new one', () => {
    const rows = scheduleRows([
      {
        id: 'v1',
        holding_id: 'h',
        symbol: 'NWND',
        grant_name: null,
        day: '2027-02-15',
        units: '20',
        ask_again_on: null,
        due: false,
      },
    ]);
    const all = [...rows, { ...nextRow(rows, 3, TODAY), grant: ' Grant 2026 ' }];
    expect(scheduleRequest(all)).toEqual([
      { id: 'v1', day: '2027-02-15', units: '20' },
      { day: '2027-05-15', units: '20', grant_name: 'Grant 2026' },
    ]);
  });

  it('adds units without floating point dust', () => {
    expect(sumUnits(['0.1', '0.2'])).toBe(0.3);
    expect(sumUnits(['20', ''])).toBe(20);
  });
});
