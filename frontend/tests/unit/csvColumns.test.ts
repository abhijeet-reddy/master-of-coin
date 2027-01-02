/** Reading any bank's CSV (#445), pure parts. Every file is made up. */
import { describe, expect, it } from 'vitest';
import { CurrencyCode, DateOrder, Direction } from '@/api/types';
import {
  allPicked,
  AmountShape,
  findLayout,
  finishedRows,
  guessColumns,
  layoutOf,
  picksOf,
  readCsv,
  saysDirection,
  type ColumnPicks,
} from '@/features/transactions/lib/csvColumns';
import { decode, isFixedLayout, readTable } from '@/features/transactions/lib/csvTable';
import {
  decimalMark,
  readAmount,
  readDate,
  readsLikeMoneyIn,
  toDecimal,
} from '@/features/transactions/lib/csvValues';

const { INR, EUR, GBP } = CurrencyCode;

const SAVINGS = `Account statement,,,,,,
Account,XX0000,,,,,
Period,01/12/2026 to 12/12/2026,,,,,

Txn Date,Value Date,Narration,Ref No,Withdrawal,Deposit,Balance
03/12/2026,03/12/2026,Rent to landlord,000041,"32,000.00",,"68,210.00"
05/12/2026,05/12/2026,Salary,000042,,"1,25,000.00","1,93,210.00"
07/12/2026,08/12/2026,Green Basket Grocers,000043,"2,145.50",,"1,91,064.50"
,,Total,,"34,145.50","1,25,000.00",
*** End of statement ***`;
const CARD = `Date,Merchant,Type,Amount
2026-12-02,Corner Books,Purchase,"₹1,299.00"
2026-12-05,Skyline Airlines,Purchase,"₹9,860.00"
2026-12-08,Skyline Airlines,Refund,"-₹1,200.00"`;

const table = (text: string) => {
  const read = readTable(text);
  if (!read) throw new Error('no table');
  return read;
};
/** The rows a file gives with MOC's own guess, and whatever the user changed in it. */
function rows(text: string, currency = INR, change: Partial<ColumnPicks> = {}) {
  const t = table(text);
  const read = readCsv(t, { ...guessColumns(t), ...change }, currency);
  return read.rows.map((r) => [r.date, r.title, r.amount]);
}

describe('dates', () => {
  it.each([
    ['2026-12-03', '2026-12-03'],
    ['2026/12/03 14:05:09', '2026-12-03'],
    ['2026-12-03T23:30:00Z', '2026-12-03'],
    ['20261203', '2026-12-03'],
    ['03 Dec 2026', '2026-12-03'],
    ['3-Dec-26', '2026-12-03'],
    ['03DEC2026', '2026-12-03'],
    ['3 December 2026', '2026-12-03'],
    ['Dec 3, 2026', '2026-12-03'],
  ])('%s reads one way', (text, day) => {
    expect(readDate(text)).toEqual({ dmy: day, mdy: day, ymd: day });
  });

  it('gives every way a numeric date can be read', () => {
    expect(readDate('03/04/2026')).toEqual({ dmy: '2026-04-03', mdy: '2026-03-04' });
    expect(readDate('25.12.2026 10:15')).toEqual({ dmy: '2026-12-25' });
    expect(readDate('05-06-07')).toEqual({
      dmy: '2007-06-05',
      mdy: '2007-05-06',
      ymd: '2005-06-07',
    });
  });

  it.each([
    '',
    '31/06/2026',
    '2026-13-01',
    '45/13/2026',
    '12.50',
    '000041',
    'May be',
    '3 Foo 2026',
  ])('%s is no date', (text) => expect(readDate(text)).toBeNull());
});

describe('amounts', () => {
  const plain = { negative: false, direction: null, currency: null };
  it.each([
    ['1,250.00', { digits: '1,250.00' }],
    ['₹500', { digits: '500', currency: 'INR' }],
    ['Rs. 1,25,000.00', { digits: '1,25,000.00', currency: 'INR' }],
    ['-₹1,200.00', { digits: '1,200.00', currency: 'INR', negative: true }],
    ['€-12.34', { digits: '12.34', currency: 'EUR', negative: true }],
    ['−12,34 EUR', { digits: '12,34', currency: 'EUR', negative: true }],
    ['(500.00)', { digits: '500.00', negative: true }],
    ['500.00-', { digits: '500.00', negative: true }],
    ['+500', { digits: '500' }],
    ["1'250.00", { digits: '1250.00' }],
    ['1 250,00', { digits: '1250,00' }],
    ['500.00 Dr', { digits: '500.00', direction: Direction.Out }],
    ['500.00CR.', { digits: '500.00', direction: Direction.In }],
    ['$5', { digits: '5', currency: '$' }],
    ['CHF 5', { digits: '5', currency: 'CHF' }],
  ])('%s', (text, expected) => expect(readAmount(text)).toEqual({ ...plain, ...expected }));

  it.each(['', '-', 'Total', 'UPQ 12345', '12/12', '--5', '€ 5 £', 'A1B2'])(
    '%s is no amount',
    (text) => expect(readAmount(text)).toBeNull()
  );

  it('keeps every digit, and never reads 12,50 as 1250', () => {
    expect(toDecimal('1,25,000.50', '.' as never)).toBe('125000.50');
    expect(toDecimal('12,50', '.' as never)).toBeNull();
    expect(toDecimal('1.250,50', ',' as never)).toBe('1250.50');
    expect(toDecimal('90071992547409931.05', '.' as never)).toBe('90071992547409931.05');
    expect(toDecimal('.50', '.' as never)).toBe('0.50');
  });

  it('takes the decimal mark that reads the whole column', () => {
    const mark = (...texts: string[]) => decimalMark(texts.flatMap((t) => readAmount(t) ?? []));
    expect(mark('1,250', '12.50')).toBe('.');
    expect(mark('1.250', '12,50')).toBe(',');
    expect(mark('1,250')).toBe('.');
  });
});

describe('finding the table', () => {
  it('skips the lines above the column names and counts them', () => {
    const t = table(SAVINGS);
    expect(t.skipped).toBe(3);
    expect(t.header).toEqual([
      'Txn Date',
      'Value Date',
      'Narration',
      'Ref No',
      'Withdrawal',
      'Deposit',
      'Balance',
    ]);
    expect(t.lines[0].line).toBe(6);
  });

  it('is not fooled by account details that look like a table', () => {
    const t = table(
      'Opening date,Opening balance\n01/01/2020,"5,000.00"\n\nDate,Details,Amount\n13/12/2026,Shop,5.00\n14/12/2026,Shop,6.00'
    );
    expect(t.header).toEqual(['Date', 'Details', 'Amount']);
  });

  it.each([
    ['semicolons and decimal commas', 'Buchungstag;Text;Betrag\n2026-12-03 10:15;Laden;-1.012,34'],
    ['tabs', 'Date\tText\tAmount\n2026-12-03\tLaden\t-1,012.34'],
    ['bars', 'Date|Text|Amount\n2026-12-03|Laden|-1012.34'],
    ['Excel formulas', 'Date,Text,Amount\n"=""2026-12-03""",Laden,"=""-1,012.34"""'],
    ['old Mac line ends', 'Date,Text,Amount\r2026-12-03,Laden,-1012.34'],
  ])('reads %s', (_, text) => {
    expect(rows(text)).toEqual([['2026-12-03', 'Laden', '-1012.34']]);
  });

  it('reads quotes, line breaks in them, and a quote that never closes', () => {
    expect(
      rows('Date,Text,Amount\n2026-12-03,"The ""Blue""\nKettle, Ltd",-5\n2026-12-04,"Inn,-6')
    ).toEqual([['2026-12-04', '"Inn', '-6']]);
    expect(rows('Date,Text,Amount\n2026-12-03,"The ""Blue""\nKettle, Ltd",-5')).toEqual([
      ['2026-12-03', 'The "Blue" Kettle, Ltd', '-5'],
    ]);
  });

  it('counts the columns of a file without names', () => {
    const t = table('2026-12-03,Corner Books,-5.00\n2026-12-04,Inn,-6.00');
    expect(t.names).toBeNull();
    expect(t.header).toEqual(['Column 1', 'Column 2', 'Column 3']);
    expect(t.lines).toHaveLength(2);
    expect(layoutOf(t, guessColumns(t))).toBeNull();
  });

  it('leaves out columns at the end that nobody fills', () => {
    const t = table('Date,Text,Amount,,\n2026-12-03,Inn,-6.00,,');
    expect(t.header).toEqual(['Date', 'Text', 'Amount']);
  });

  it('finds nothing in a file without dates and amounts', () => {
    expect(readTable('name,city\nA,B')).toBeNull();
    expect(readTable('')).toBeNull();
  });

  it('knows the layout the server reads', () => {
    expect(isFixedLayout('id,time,merchant,type,amount,card\r\n1,2')).toBe(true);
    expect(isFixedLayout('"ID", "Time",Merchant,Type,Amount,Card')).toBe(true);
    expect(isFixedLayout(CARD)).toBe(false);
  });

  it('reads the encodings banks use', () => {
    const bytes = (...b: number[]) => new Uint8Array(b).buffer;
    expect(decode(bytes(0xef, 0xbb, 0xbf, 0xc3, 0xa9))).toBe('é');
    expect(decode(bytes(0xff, 0xfe, 0xe9, 0))).toBe('é');
    expect(decode(bytes(0xa3, 0x35))).toBe('£5');
  });
});

describe('matching columns', () => {
  it('guesses separate columns for money out and in', () => {
    const t = table(SAVINGS);
    const picks = guessColumns(t);
    expect(picks).toMatchObject({
      date: 0,
      description: 2,
      shape: AmountShape.Two,
      moneyOut: 4,
      moneyIn: 5,
    });
    expect(allPicked(picks)).toBe(true);
    // Every date reads both ways, so the rows wait for an answer.
    const asked = readCsv(t, picks, INR);
    expect(asked.order.options).toEqual([DateOrder.Dmy, DateOrder.Mdy]);
    expect(asked.order.sample).toBe('03/12/2026');
    expect(finishedRows(asked)).toBeNull();

    const read = readCsv(t, { ...picks, order: DateOrder.Dmy }, INR);
    expect(finishedRows(read)).toEqual([
      { date: '2026-12-03', title: 'Rent to landlord', amount: '-32000.00' },
      { date: '2026-12-05', title: 'Salary', amount: '125000.00' },
      { date: '2026-12-07', title: 'Green Basket Grocers', amount: '-2145.50' },
    ]);
    expect(read.leftOut.map(({ line, why }) => [line, why])).toEqual([
      [9, 'has no date'],
      [10, 'has no date and no amount'],
    ]);
  });

  it('guesses that plain amounts are money out on a card, and in on an account', () => {
    expect(rows(CARD)).toEqual([
      ['2026-12-02', 'Corner Books', '-1299.00'],
      ['2026-12-05', 'Skyline Airlines', '-9860.00'],
      ['2026-12-08', 'Skyline Airlines', '1200.00'],
    ]);
    expect(rows(CARD, INR, { plain: Direction.In })[0][2]).toBe('1299.00');
    expect(
      rows('Date,Details,Amount\n2026-12-02,Inn,-5\n2026-12-03,Pay,90\n2026-12-04,Inn,-6', EUR).map(
        (r) => r[2]
      )
    ).toEqual(['-5', '90', '-6']);
  });

  it('takes the direction from a column of its own, or from the amount', () => {
    const beside =
      'Date,Details,Amount,Dr / Cr\n2026-12-02,Inn,5.00,DR\n2026-12-03,Pay,90.00,CR\n2026-12-04,Fee,-1.00,DR\n2026-12-05,Odd,1.00,?';
    expect(rows(beside).map((r) => r[2])).toEqual(['-5.00', '90.00', '-1.00']);
    const inside = table(
      'Date,Details,Amount\n2026-12-02,Inn,5.00 Dr\n2026-12-03,Pay,"1,090.00 Cr"'
    );
    expect(saysDirection(inside, 2)).toBe(true);
    expect(readCsv(inside, guessColumns(inside), INR).rows.map((r) => r.amount)).toEqual([
      '-5.00',
      '1090.00',
    ]);
  });

  it('reads a minus in the money out column by what the whole column does', () => {
    const file = (a: string, b: string) =>
      rows(
        `Date,Details,Debit,Credit\n2026-12-02,Inn,${a},\n2026-12-03,Inn,${b},0.00\n2026-12-04,Pay,0.00,7`
      ).map((r) => r[2]);
    expect(file('-5.00', '-6.00')).toEqual(['-5.00', '-6.00', '7']);
    expect(file('5.00', '-6.00')).toEqual(['-5.00', '6.00', '7']);
  });

  it('prefers a description that most rows have', () => {
    const t = table(
      'Date,Partner Name,Reference text,Amount\n2026-12-02,Inn,,-5.00\n2026-12-03,Shop,,-6.00\n2026-12-04,Employer,Salary,90'
    );
    expect(guessColumns(t).description).toBe(1);
  });

  it('finds the money in column of a month with nothing paid in', () => {
    const t = table('Date,Details,Paid out,Paid in,Balance\n2026-12-02,Inn,5.00,,1');
    expect(guessColumns(t)).toMatchObject({ shape: AmountShape.Two, moneyOut: 2, moneyIn: 3 });
  });

  it('guesses the columns of a month with one row and a closing line', () => {
    const t = table(
      'Date,Transaction Details,Amount,Debit/Credit\n05/12/2026,Corner Books,"₹1,299.00",Debit\n** End of Statement **,,,'
    );
    const picks = guessColumns(t);
    expect(picks).toMatchObject({ date: 0, description: 1, amount: 2, direction: 3 });
    const read = readCsv(t, { ...picks, order: DateOrder.Dmy }, INR);
    expect(read.rows).toEqual([{ date: '2026-12-05', title: 'Corner Books', amount: '-1299.00' }]);
    expect(read.leftOut).toHaveLength(1);
  });

  it('guesses the columns when there are more lines around the rows than rows', () => {
    const stars = '********,********,********,********,********,********,********';
    const t = table(
      [
        'Account statement,,,,,,',
        stars,
        'Date,Narration,Chq./Ref.No.,Value Dt,Withdrawal Amt.,Deposit Amt.,Closing Balance',
        stars,
        '05/12/26,Corner Books,0000000041,05/12/26,"1,299.00",,"68,210.00"',
        '25/12/26,Salary,0000000042,25/12/26,,"90,000.00","1,58,210.00"',
        stars,
        'STATEMENT SUMMARY :-,,,,,,',
        'Opening Balance,,Debits,Credits,Closing Bal,,',
        '"69,509.00",,"1,299.00","90,000.00","1,58,210.00",,',
        'Generated On: 31-Dec-2026,,Dr Count 1,Cr Count 1,,,',
        'This is a computer generated statement,,,,,,',
      ].join('\n')
    );
    const picks = guessColumns(t);
    expect(picks).toMatchObject({
      date: 0,
      description: 1,
      shape: AmountShape.Two,
      moneyOut: 4,
      moneyIn: 5,
    });
    const read = readCsv(t, picks, INR);
    expect(finishedRows(read)).toEqual([
      { date: '2026-12-05', title: 'Corner Books', amount: '-1299.00' },
      { date: '2026-12-25', title: 'Salary', amount: '90000.00' },
    ]);
    expect(read.rows.length + read.leftOut.length).toBe(t.lines.length);
  });

  it('knows when nothing in the file says which way the money went', () => {
    const way = (amounts: string[], change: Partial<ColumnPicks> = {}, more = '') => {
      const t = table(
        `Date,Details,Amount\n${amounts.map((a, i) => `2026-12-0${i + 2},Inn,${a}`).join('\n')}${more}`
      );
      return readCsv(t, { ...guessColumns(t), ...change }, INR).oneWay;
    };
    expect(way(['5.00', '90.00'])).toBe(Direction.Out);
    expect(way(['5.00', '90.00'], { plain: Direction.In })).toBe(Direction.In);
    // A minus in the total below the rows says nothing about them.
    expect(way(['5.00', '90.00'], {}, '\n,Total,-95.00')).toBe(Direction.Out);
    expect(way(['5.00', '-90.00'])).toBeNull();
    expect(way(['5.00', '90.00 Cr'])).toBeNull();
    for (const text of [CARD, SAVINGS, 'Date,Details,Amount,Type\n2026-12-02,Inn,5.00,Debit']) {
      const t = table(text);
      expect(readCsv(t, guessColumns(t), INR).oneWay).toBeNull();
    }
  });

  it.each([
    ['PAYMENT RECEIVED. THANK YOU', true],
    ['Online payment - thank you', true],
    ['Refund from Corner Books', true],
    ['Reversal of fee', true],
    ['CASHBACK', true],
    ['Card payment to Corner Books', false],
    ['Night Owl Cinema', false],
    // Picked out too, which is why a row is only ever asked about.
    ['Cashback Cafe', true],
  ])('%s reads like money in: %s', (title, like) => {
    expect(readsLikeMoneyIn(title)).toBe(like);
  });

  it('never loses a line without saying why', () => {
    const t = table(
      'Date,Details,Out,In\n2026-12-02,Inn,5.00,\n2026-12-03,Shop, a comma,6.00\n2026-12-04,Both,1.00,2.00\n2026-12-05,Neither,,\n2026-12-06,Nil,0.00,0.00\n2026-12-07,,7.00,\n2026-12-08,Bad,7.0.0,\nsoon,Later,7.00,'
    );
    const read = readCsv(t, guessColumns(t), EUR);
    expect(read.rows.map((r) => r.title)).toEqual(['Inn', 'No description']);
    expect(read.leftOut.map((l) => l.why)).toEqual([
      'has an amount MOC can’t read',
      'has money in and money out',
      'has no amount',
      'has an amount of 0',
      'has an amount MOC can’t read',
      'has a date MOC can’t read',
    ]);
    expect(read.rows.length + read.leftOut.length).toBe(t.lines.length);
  });

  it('refuses a line with more columns than names', () => {
    const t = table(
      'Date,Details,Amount\n2026-12-02,Inn,5.00\n2026-12-03,Inn,1,250.00\n2026-12-04,Inn,5.00,'
    );
    const read = readCsv(t, guessColumns(t), EUR);
    expect(read.rows).toHaveLength(2);
    expect(read.leftOut).toMatchObject([{ line: 3, why: 'has more columns than names' }]);
  });
});

describe('currencies', () => {
  it('uses the account currency when the file has none', () => {
    const plain = 'Date,Details,Amount\n2026-12-02,Inn,5.00';
    for (const c of [EUR, GBP, INR]) expect(rows(plain, c)).toHaveLength(1);
  });

  it('says so when the file is in another currency', () => {
    const t = table(CARD);
    const read = readCsv(t, guessColumns(t), EUR);
    expect(read).toMatchObject({ rows: [], foreign: 'INR' });
  });

  it('leaves out single rows in another currency, by symbol or by column', () => {
    const t = table(
      'Date,Details,Amount,Currency\n2026-12-02,Inn,-5.00,EUR\n2026-12-03,Pub,-6.00,GBP'
    );
    const read = readCsv(t, guessColumns(t), EUR);
    expect(read.rows.map((r) => r.title)).toEqual(['Inn']);
    expect(read.leftOut).toMatchObject([{ line: 3, why: 'is in GBP' }]);
    expect(read.foreign).toBeNull();
    // What a purchase abroad cost there is not the currency of the amount.
    expect(
      rows('Date,Details,Amount,Original currency\n2026-12-03,Pub,-6.00,GBP', EUR)
    ).toHaveLength(1);
  });
});

describe('dates that read two ways', () => {
  const file = (...dates: string[]) =>
    table(`Date,Details,Amount\n${dates.map((d) => `${d},Inn,-5.00`).join('\n')}`);
  const choice = (order: DateOrder | null, ...dates: string[]) =>
    readCsv(file(...dates), { ...guessColumns(file(...dates)), order }, EUR).order;

  it('asks, unless one date in the file settles it', () => {
    expect(choice(null, '03/04/2026', '05/04/2026')).toMatchObject({
      options: [DateOrder.Dmy, DateOrder.Mdy],
      order: null,
    });
    expect(choice(null, '03/04/2026', '25/04/2026')).toMatchObject({
      options: [],
      order: DateOrder.Dmy,
      known: DateOrder.Dmy,
    });
    expect(choice(null, '2026-04-03')).toMatchObject({ options: [], known: null });
  });

  it('does not ask whether 03/12/26 is from 2003', () => {
    const year = new Date().getFullYear() % 100;
    expect(choice(null, `03/12/${year - 1}`, `28/12/${year - 1}`)).toMatchObject({
      options: [],
      order: DateOrder.Dmy,
    });
    expect(choice(null, `03/12/${year - 1}`).options).toEqual([DateOrder.Dmy, DateOrder.Mdy]);
    // No way to read it is recent, so none is ruled out.
    expect(choice(null, '12-11-10').options).toHaveLength(3);
  });

  it('asks when the dates contradict each other', () => {
    expect(choice(null, '25/12/2026', '12/25/2026', '01/02/2026').options).toEqual([
      DateOrder.Dmy,
      DateOrder.Mdy,
    ]);
  });

  it('does not remember an order from dates that read the same both ways', () => {
    expect(choice(null, '05/05/2026')).toMatchObject({ options: [], known: null });
    expect(choice(DateOrder.Mdy, '05/05/2026').known).toBe(DateOrder.Mdy);
  });

  it('uses a remembered order only when it can read the file', () => {
    expect(choice(DateOrder.Mdy, '03/04/2026')).toMatchObject({ order: DateOrder.Mdy });
    expect(choice(DateOrder.Mdy, '25/04/2026')).toMatchObject({
      order: DateOrder.Dmy,
      known: DateOrder.Dmy,
    });
  });
});

describe('remembering', () => {
  it.each([
    ['two columns', SAVINGS, { order: DateOrder.Dmy }],
    ['one column', CARD, { plain: Direction.In }],
  ])('gives the same picks back for %s', (_, text, change) => {
    const t = table(text);
    const picks = { ...guessColumns(t), ...change };
    const layout = layoutOf(t, picks);
    const next = table(text.replace(/Date/g, 'DATE'));
    const found = findLayout(next, layout ? [layout] : []);
    expect(found).toBe(layout);
    if (found) expect(readCsv(next, picksOf(found), INR)).toEqual(readCsv(t, picks, INR));
  });

  it('does not take other columns for the same', () => {
    const layout = layoutOf(table(CARD), guessColumns(table(CARD)));
    const other = table(CARD.replace('Merchant,Type', 'Type,Merchant'));
    expect(findLayout(other, layout ? [layout] : [])).toBeUndefined();
  });
});
