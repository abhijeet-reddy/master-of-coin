/** What an account holds, as typed in the account form and the holding dialogs. */
import { z } from 'zod';
import type {
  HoldingRequest,
  InstrumentMatch,
  InstrumentPrice,
  StartUnitsRequest,
} from '@/api/types';

/** The server stores this many decimals of a unit or a price. */
export const UNIT_DECIMALS = 10;

/** A plain decimal, 0 or more, with at most `decimals` places. */
export const isAmount = (v: string, decimals: number) =>
  new RegExp(`^(\\d+(\\.\\d{0,${decimals}})?|\\.\\d{1,${decimals}})$`).test(v.trim());
export const isUnits = (v: string) => isAmount(v, UNIT_DECIMALS);
export const isCash = (v: string) => isAmount(v, 2);
const isPositive = (v: string) => isUnits(v) && Number(v) > 0;

export const UNITS_ERROR = 'Enter the number of units, e.g. 10 or 0.015';
export const CASH_ERROR = 'Enter an amount, e.g. 25 or 25.50';
export const PRICE_ERROR = 'Enter the price of one unit';

export const holdingShape = z.object({
  instrument: z.custom<InstrumentMatch | null>(),
  /** The market's answer for the instrument; null while it is on its way. */
  quote: z.custom<InstrumentPrice | null>(),
  units: z.string(),
  /** Typed, when the market has no price. */
  price: z.string(),
  /** Already in the account, or paid for the units, depending on the form. */
  cash: z.string(),
});
export type HoldingValues = z.infer<typeof holdingShape>;

export const emptyHolding: HoldingValues = {
  instrument: null,
  quote: null,
  units: '',
  price: '',
  cash: '',
};

/** The market answered, but without a price. */
export const needsPrice = (v: Pick<HoldingValues, 'instrument' | 'quote'>) =>
  !!v.instrument && !!v.quote && v.quote.price === null;

export type HoldingErrors = Partial<Record<keyof HoldingValues, string>>;

export function holdingErrors(v: HoldingValues): HoldingErrors {
  const out: HoldingErrors = {};
  if (!v.instrument) out.instrument = 'Find what you hold, then pick it from the list';
  // 0 is for a grant of which nothing has vested yet.
  if (!isUnits(v.units)) out.units = UNITS_ERROR;
  if (needsPrice(v) && !isPositive(v.price)) out.price = PRICE_ERROR;
  if (v.cash.trim() && !isCash(v.cash)) out.cash = CASH_ERROR;
  return out;
}

export function addHoldingIssues(v: HoldingValues, ctx: z.RefinementCtx, at: string[] = []) {
  for (const [field, message] of Object.entries(holdingErrors(v)))
    ctx.addIssue({ code: 'custom', path: [...at, field], message });
}

export const isPositiveUnits = isPositive;

/** Null until something is picked. */
export function holdingRequest(v: HoldingValues): HoldingRequest | null {
  if (!v.instrument) return null;
  return {
    ...v.instrument,
    units: v.units.trim(),
    ...(needsPrice(v) ? { price: v.price.trim() } : {}),
  };
}

export function startUnitsRequest(v: HoldingValues): StartUnitsRequest {
  const holding = holdingRequest(v);
  return { cash: v.cash.trim() || '0', holdings: holding ? [holding] : [] };
}
