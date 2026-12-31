import { describe, expect, it } from 'vitest';
import {
  HoldingChangeKind,
  HoldingKind,
  PriceRefreshStatus,
  PriceSourceType,
  type InstrumentPrice,
  type PriceRefreshReport,
} from '@/api/types';
import {
  emptyHolding,
  holdingErrors,
  holdingRequest,
  isCash,
  isUnits,
  startUnitsRequest,
  type HoldingValues,
} from '@/features/accounts/forms/holdingForm';
import {
  changeTitle,
  formatPrice,
  formatUnits,
  priceLine,
  pricesLine,
  refreshOutcome,
  unitsAfter,
} from '@/features/accounts/lib/unitsModel';
import { createFormatters } from '@/lib/format';

const fmt = createFormatters();
const instrument = {
  symbol: 'NWND',
  exchange: 'US',
  name: 'Northwind Inc',
  kind: HoldingKind.Stock,
  price_currency: 'USD',
};
const quote: InstrumentPrice = {
  price: '62.5',
  price_currency: 'USD' as InstrumentPrice['price_currency'],
  day: '2026-12-30',
  source: PriceSourceType.Eodhd,
  problem: null,
};
const picked: HoldingValues = { ...emptyHolding, instrument, quote, units: '10' };

describe('what an account holds, as typed (#418)', () => {
  it('takes plain decimals only', () => {
    for (const ok of ['10', '0.015', '.5', '10.', '0.0000000001']) expect(isUnits(ok)).toBe(true);
    for (const bad of ['', '-1', '1e3', '1,5', 'ten', '0.00000000001', '.'])
      expect(isUnits(bad)).toBe(false);
    expect(isCash('25.50')).toBe(true);
    expect(isCash('25.505')).toBe(false);
  });

  it('asks for a price only when the market has none', () => {
    expect(holdingErrors(picked)).toEqual({});
    expect(holdingErrors(emptyHolding)).toHaveProperty('instrument');
    expect(holdingErrors({ ...picked, units: '' })).toHaveProperty('units');
    expect(holdingErrors({ ...picked, units: '0' })).toEqual({});
    const none = { ...picked, quote: { ...quote, price: null, problem: 'No prices.' } };
    expect(holdingErrors(none)).toHaveProperty('price');
    expect(holdingErrors({ ...none, price: '50' })).toEqual({});
    expect(holdingRequest({ ...none, price: '50' })).toMatchObject({ units: '10', price: '50' });
    // A price typed before another symbol was picked is not sent.
    expect(holdingRequest({ ...picked, price: '50' })).not.toHaveProperty('price');
  });

  it('starts with zero cash when it is left blank', () => {
    expect(startUnitsRequest(picked).cash).toBe('0');
    expect(startUnitsRequest({ ...picked, cash: ' 25 ' }).cash).toBe('25');
  });
});

describe('words for units and prices (#418)', () => {
  it('keeps every digit that was given', () => {
    expect(formatUnits('0.0150000001', fmt)).toBe('0.0150000001');
    expect(formatPrice('62.5', 'USD', fmt)).toContain('62.50');
    expect(formatPrice('0.9742', 'GBP', fmt)).toContain('0.9742');
    expect(formatPrice('49938.201910537', 'USD', fmt)).toContain('49,938.2019');
  });

  it('says how fresh a price is and who gave it', () => {
    const h = { price_day: '2026-12-30', price_source: PriceSourceType.Eodhd };
    expect(priceLine(h, fmt)).toBe('Closing price 30 Dec 2026, EODHD');
    expect(priceLine({ ...h, price_source: PriceSourceType.User }, fmt)).toBe(
      'Price you typed on 30 Dec 2026'
    );
    expect(pricesLine({ price_day: '2026-12-30', price_old: false }, fmt)).toBe(
      'Prices from 30 Dec'
    );
    expect(pricesLine({ price_day: '2026-12-22', price_old: true }, fmt)).toBe('Old price, 22 Dec');
    expect(pricesLine({ price_day: null }, fmt)).toBe('Cash only');
  });

  it('names a change', () => {
    expect(changeTitle({ kind: HoldingChangeKind.Sell, symbol: 'NWND', name: 'Northwind' })).toBe(
      'Sold, NWND'
    );
    expect(changeTitle({ kind: HoldingChangeKind.Start, symbol: null, name: null })).toBe(
      'Starting cash'
    );
    const isin = { symbol: 'INE062A01020', name: 'SBIN' };
    expect(changeTitle({ kind: HoldingChangeKind.Start, ...isin })).toBe('Starting units, SBIN');
  });

  it('works out the units after a change without floating point dust', () => {
    expect(unitsAfter(HoldingChangeKind.Buy, '0.1', '0.2')).toBe(0.3);
    expect(unitsAfter(HoldingChangeKind.Sell, '10', '4')).toBe(6);
    expect(unitsAfter(HoldingChangeKind.Correction, '10', '8')).toBe(8);
    expect(unitsAfter(HoldingChangeKind.Buy, '10', '')).toBeNull();
  });

  it('never calls a failed refresh a success', () => {
    const report = (status: PriceRefreshStatus, error: string | null): PriceRefreshReport => ({
      summary: {
        updated: Number(status === PriceRefreshStatus.Updated),
        up_to_date: Number(status === PriceRefreshStatus.UpToDate),
        failed: Number(status === PriceRefreshStatus.Failed),
        by_hand: Number(status === PriceRefreshStatus.ByHand),
      },
      symbols: [{ ...instrument, status, error }],
      stale_rates: [],
    });
    expect(refreshOutcome(report(PriceRefreshStatus.Updated, null))).toMatchObject({
      ok: true,
      title: 'Prices updated',
    });
    expect(refreshOutcome(report(PriceRefreshStatus.UpToDate, null)).ok).toBe(true);
    const failed = refreshOutcome(report(PriceRefreshStatus.Failed, 'EODHD did not answer.'));
    expect(failed.ok).toBe(false);
    expect(failed.description).toBe('NWND: EODHD did not answer. The last price stays.');
    expect(refreshOutcome(report(PriceRefreshStatus.ByHand, null)).ok).toBe(false);
  });
});
