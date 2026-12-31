// Investment provider types matching backend DTOs

/** Supported investment provider types */
export enum InvestmentProviderType {
  TRADING_212 = 'TRADING_212',
  ZERODHA = 'ZERODHA',
}

/** What an account follows at Zerodha. One sign-in serves both. */
export enum ZerodhaProduct {
  /** Shares and ETFs. */
  Kite = 'KITE',
  /** Mutual funds. */
  Coin = 'COIN',
}

export interface ZerodhaState {
  product: ZerodhaProduct;
  units_read_at: string | null;
  /** What went wrong at the last read, or what it left out. */
  read_problem: string | null;
  /** False from 6 AM in India until the next sign-in. Prices still update. */
  signed_in: boolean;
}

/** Investment provider record (from GET /investment-providers) */
export interface InvestmentProvider {
  id: string;
  user_id: string;
  account_id: string;
  provider_type: InvestmentProviderType;
  is_active: boolean;
  created_at: string;
  updated_at: string;
  /** Zerodha only. */
  zerodha?: ZerodhaState;
}

/** POST /investment-providers/zerodha/sign-in */
export interface ZerodhaSignInRequest {
  account_id: string;
  /** Needed for an account that isn't connected yet. */
  product?: ZerodhaProduct;
  /** Needed the first time. Both or neither. */
  api_key?: string;
  api_secret?: string;
}

export interface ZerodhaSignInResponse {
  /** Null when today's session still worked: the units have been read then. */
  login_url: string | null;
}

/** Request to connect a brokerage provider (POST /investment-providers) */
export interface ConnectInvestmentProviderRequest {
  account_id: string;
  provider_type: InvestmentProviderType;
  api_key: string;
  api_secret: string;
  environment?: string;
}
