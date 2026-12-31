/** The investment providers an account can sync from. */
import { InvestmentProviderType, ZerodhaProduct, type InvestmentProvider } from '@/api/types';

export const BROKER_NAME: Record<InvestmentProviderType, string> = {
  [InvestmentProviderType.TRADING_212]: 'Trading 212',
  [InvestmentProviderType.ZERODHA]: 'Zerodha',
};

export const BROKER_OPTIONS = Object.values(InvestmentProviderType).map((value) => ({
  value,
  label: BROKER_NAME[value],
}));

export const ZERODHA_PRODUCT_NAME: Record<ZerodhaProduct, string> = {
  [ZerodhaProduct.Kite]: 'Kite',
  [ZerodhaProduct.Coin]: 'Coin',
};

/** The name of a connection: "Trading 212", "Zerodha Kite". */
export function connectionName(
  p: Pick<InvestmentProvider, 'provider_type'> & {
    zerodha?: Pick<NonNullable<InvestmentProvider['zerodha']>, 'product'>;
  }
): string {
  const name = BROKER_NAME[p.provider_type];
  return p.zerodha ? `${name} ${ZERODHA_PRODUCT_NAME[p.zerodha.product]}` : name;
}

/** What the forms need to know about the Zerodha accounts connected already. */
export interface ZerodhaLinks {
  /** Its API key is stored, and one key serves every account. */
  hasKey: boolean;
  /** Products another account follows. */
  taken: ZerodhaProduct[];
}

export function zerodhaLinks(
  providers: readonly Pick<InvestmentProvider, 'zerodha'>[] | undefined
): ZerodhaLinks {
  const taken = (providers ?? []).flatMap((p) => (p.zerodha ? [p.zerodha.product] : []));
  return { hasKey: taken.length > 0, taken };
}
