/** The investment providers an account can sync from. */
import { InvestmentProviderType } from '@/api/types';

export const BROKER_NAME: Record<InvestmentProviderType, string> = {
  [InvestmentProviderType.TRADING_212]: 'Trading 212',
};

export const BROKER_OPTIONS = Object.values(InvestmentProviderType).map((value) => ({
  value,
  label: BROKER_NAME[value],
}));
