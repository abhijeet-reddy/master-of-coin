/** Account create/edit form: schema, defaults and request builders. */
import { z } from 'zod';
import { AccountType, CurrencyCode, type Account } from '@/api/types';
import {
  InvestmentProviderType,
  ZerodhaProduct,
  type ConnectInvestmentProviderRequest,
  type ZerodhaSignInRequest,
} from '@/api/types/investmentProvider';
import type { StartUnitsRequest } from '@/api/types/holding';
import { SELECTABLE_TYPES } from '@/lib/accountTypes';
import { ZERODHA_PRODUCT_NAME, type ZerodhaLinks } from '../lib/brokers';
import { addHoldingIssues, emptyHolding, holdingShape, startUnitsRequest } from './holdingForm';

export const NAME_MAX = 100;
export const NOTES_MAX = 500;

export enum BrokerEnv {
  Live = 'live',
  Demo = 'demo',
}

export const ENV_OPTIONS = [
  { value: BrokerEnv.Live, label: 'Live' },
  { value: BrokerEnv.Demo, label: 'Demo (practice)' },
];

/** How a new investment account's value is set. */
export enum ValueChoice {
  Units = 'units',
  Synced = 'synced',
  Manual = 'manual',
}

/** What connecting a provider needs, on its own or inside the account form. */
const brokerShape = {
  provider: z.enum(InvestmentProviderType),
  api_key: z.string(),
  api_secret: z.string(),
  /** Trading 212 only. */
  environment: z.enum([BrokerEnv.Live, BrokerEnv.Demo]),
  /** Zerodha only. */
  product: z.enum(ZerodhaProduct),
  /** Not typed: what is connected already, filled in when the form is checked. */
  links: z.custom<ZerodhaLinks>(),
};

/** Standalone connect (from the Connect dialog or the provider panel). */
export const brokerSchema = z.object(brokerShape).superRefine(addBrokerIssues);
export type BrokerFormValues = z.infer<typeof brokerSchema>;

export const brokerDefaults = (
  provider = InvestmentProviderType.TRADING_212
): BrokerFormValues => ({
  provider,
  api_key: '',
  api_secret: '',
  environment: BrokerEnv.Live,
  product: ZerodhaProduct.Kite,
  links: { hasKey: false, taken: [] },
});

function addBrokerIssues(v: BrokerFormValues, ctx: z.RefinementCtx) {
  const issue = (path: string, message: string) =>
    ctx.addIssue({ code: 'custom', path: [path], message });
  const key = v.api_key.trim();
  const secret = v.api_secret.trim();
  if (v.provider === InvestmentProviderType.ZERODHA) {
    if (v.links.taken.includes(v.product))
      issue('product', `Another account follows ${ZERODHA_PRODUCT_NAME[v.product]} already`);
    // The stored key is used when neither is typed.
    if (v.links.hasKey && !key && !secret) return;
  }
  if (!key) issue('api_key', 'API key is required');
  if (!secret) issue('api_secret', 'API secret is required');
}

const amount = (v: string) => v.trim() === '' || Number.isFinite(Number(v));

export const accountSchema = z
  .object({
    name: z
      .string()
      .trim()
      .min(1, 'Name is required')
      .max(NAME_MAX, `Keep the name under ${NAME_MAX} characters`),
    account_type: z.enum(SELECTABLE_TYPES as [AccountType, ...AccountType[]], {
      error: 'Pick a type',
    }),
    currency: z.string().min(1, 'Pick a currency'),
    /** Create only. Blank means 0. */
    initial_balance: z.string().refine(amount, 'Enter a number, e.g. 250 or -80.50'),
    notes: z.string().max(NOTES_MAX, `Keep notes under ${NOTES_MAX} characters`),
    /** Create only, investment only. */
    method: z.enum(ValueChoice),
    holding: holdingShape,
    ...brokerShape,
  })
  .superRefine((v, ctx) => {
    if (v.account_type !== AccountType.INVESTMENT) return;
    if (v.method === ValueChoice.Units) addHoldingIssues(v.holding, ctx, ['holding']);
    if (v.method === ValueChoice.Synced) addBrokerIssues(v, ctx);
  });

export type AccountFormValues = z.infer<typeof accountSchema>;

export function accountDefaults(
  account: Account | undefined,
  defaultCurrency: string,
  type?: AccountType
): AccountFormValues {
  return {
    name: account?.name ?? '',
    account_type:
      account?.account_type && SELECTABLE_TYPES.includes(account.account_type)
        ? account.account_type
        : (type ?? AccountType.CHECKING),
    currency: account ? String(account.currency) : defaultCurrency,
    initial_balance: '',
    notes: account?.notes ?? '',
    method: ValueChoice.Manual,
    holding: emptyHolding,
    ...brokerDefaults(),
  };
}

type Synced = Pick<AccountFormValues, 'account_type' | 'method' | 'provider'>;

const isSynced = (v: Synced) =>
  v.account_type === AccountType.INVESTMENT && v.method === ValueChoice.Synced;

/** Zerodha holds everything in rupees, so its accounts are in INR. */
export const followsZerodha = (v: Synced) =>
  isSynced(v) && v.provider === InvestmentProviderType.ZERODHA;

export interface CreateAccountBody {
  name: string;
  account_type: string;
  currency: string;
  initial_balance?: number;
  notes?: string;
  units?: StartUnitsRequest;
}

export function buildCreateRequest(v: AccountFormValues): CreateAccountBody {
  const body: CreateAccountBody = {
    name: v.name.trim(),
    account_type: v.account_type,
    currency: followsZerodha(v) ? CurrencyCode.INR : v.currency,
  };
  const investment = v.account_type === AccountType.INVESTMENT;
  const manual = !investment || v.method === ValueChoice.Manual;
  if (investment && v.method === ValueChoice.Units) body.units = startUnitsRequest(v.holding);
  const bal = v.initial_balance.trim();
  if (manual && bal !== '' && Number(bal) !== 0) body.initial_balance = Number(bal);
  if (v.notes.trim()) body.notes = v.notes.trim();
  return body;
}

/** Only what changed. Notes can be cleared by sending an empty string. */
export function buildUpdateRequest(
  v: AccountFormValues,
  before: Account
): Partial<{ name: string; account_type: string; currency: string; notes: string }> {
  const out: Partial<{ name: string; account_type: string; currency: string; notes: string }> = {};
  const name = v.name.trim();
  if (name !== before.name) out.name = name;
  if (v.account_type !== before.account_type) out.account_type = v.account_type;
  if (v.currency !== String(before.currency)) out.currency = v.currency;
  const notes = v.notes.trim();
  if (notes !== (before.notes ?? '').trim()) out.notes = notes;
  return out;
}

/** The brokerage connection to make after creating an investment account, or null. */
export const buildConnectRequest = (
  v: AccountFormValues,
  accountId: string
): ConnectRequest | null => (isSynced(v) ? connectRequest(v, accountId) : null);

/** Zerodha is connected by signing in there; the others take a permanent key. */
export type ConnectRequest =
  | { zerodha: ZerodhaSignInRequest }
  | { zerodha?: undefined; key: ConnectInvestmentProviderRequest };

export function connectRequest(v: BrokerFormValues, accountId: string): ConnectRequest {
  const api_key = v.api_key.trim();
  const api_secret = v.api_secret.trim();
  if (v.provider === InvestmentProviderType.ZERODHA)
    return {
      zerodha: {
        account_id: accountId,
        product: v.product,
        ...(api_key ? { api_key, api_secret } : {}),
      },
    };
  const key = {
    account_id: accountId,
    provider_type: v.provider,
    api_key,
    api_secret,
    environment: v.environment,
  };
  return { key };
}
