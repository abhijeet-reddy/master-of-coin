/** Accounts valued by units x market price, and the price sources. */
import { apiClient } from './client';
import type {
  AccountHoldings,
  AddHoldingRequest,
  DueVest,
  HoldingChangeRequest,
  InstrumentMatch,
  InstrumentPrice,
  InstrumentSearch,
  PriceRefreshReport,
  PriceSource,
  PriceSourceType,
  StartUnitsRequest,
  ValueHistory,
  ValueMethod,
  ValuePreview,
  VestAnswer,
  VestRequest,
} from './types/holding';

/** Fetching a price can mean asking two sources, so allow longer than the usual 10 seconds. */
const PRICE_TIMEOUT = { timeout: 45_000 };

export async function getHoldings(accountId: string): Promise<AccountHoldings> {
  return (await apiClient.get<AccountHoldings>(`/accounts/${accountId}/holdings`)).data;
}

export async function getValueHistory(accountId: string, days: number): Promise<ValueHistory> {
  const url = `/accounts/${accountId}/value-history`;
  return (await apiClient.get<ValueHistory>(url, { params: { days } })).data;
}

export async function setValueMethod(
  accountId: string,
  body: { method: ValueMethod; units?: StartUnitsRequest }
): Promise<AccountHoldings> {
  const url = `/accounts/${accountId}/value-method`;
  return (await apiClient.put<AccountHoldings>(url, body, PRICE_TIMEOUT)).data;
}

export async function addHolding(
  accountId: string,
  body: AddHoldingRequest
): Promise<AccountHoldings> {
  const url = `/accounts/${accountId}/holdings`;
  return (await apiClient.post<AccountHoldings>(url, body, PRICE_TIMEOUT)).data;
}

export async function changeHolding(
  accountId: string,
  body: HoldingChangeRequest
): Promise<AccountHoldings> {
  return (await apiClient.post<AccountHoldings>(`/accounts/${accountId}/holding-changes`, body))
    .data;
}

export async function removeHolding(holdingId: string): Promise<AccountHoldings> {
  return (await apiClient.delete<AccountHoldings>(`/holdings/${holdingId}`)).data;
}

export async function setHoldingPrice(holdingId: string, price: string): Promise<AccountHoldings> {
  return (await apiClient.put<AccountHoldings>(`/holdings/${holdingId}/price`, { price })).data;
}

/** Every vest of a holding still to come; one left out is removed. */
export async function setSchedule(
  holdingId: string,
  vests: VestRequest[]
): Promise<AccountHoldings> {
  return (await apiClient.put<AccountHoldings>(`/holdings/${holdingId}/vests`, { vests })).data;
}

export async function getDueVests(): Promise<DueVest[]> {
  return (await apiClient.get<DueVest[]>('/vests/due')).data;
}

export async function answerVest(vestId: string, answer: VestAnswer): Promise<AccountHoldings> {
  return (await apiClient.post<AccountHoldings>(`/vests/${vestId}/answer`, answer)).data;
}

export async function refreshPrices(accountId: string): Promise<PriceRefreshReport> {
  const url = `/accounts/${accountId}/prices/refresh`;
  return (await apiClient.post<PriceRefreshReport>(url, undefined, PRICE_TIMEOUT)).data;
}

/** Uses one of the user's daily lookups, so call it on request, never while typing. */
export async function searchInstruments(q: string): Promise<InstrumentSearch> {
  const config = { params: { q }, ...PRICE_TIMEOUT };
  return (await apiClient.get<InstrumentSearch>('/instruments/search', config)).data;
}

export async function getInstrumentPrice(params: InstrumentMatch): Promise<InstrumentPrice> {
  const config = { params, ...PRICE_TIMEOUT };
  return (await apiClient.get<InstrumentPrice>('/instruments/price', config)).data;
}

export interface ValuePreviewParams {
  units: string;
  price: string;
  price_currency: string;
  cash?: string;
  currency: string;
}

export async function previewValue(params: ValuePreviewParams): Promise<ValuePreview> {
  return (await apiClient.get<ValuePreview>('/instruments/value', { params })).data;
}

export async function listPriceSources(): Promise<PriceSource[]> {
  return (await apiClient.get<PriceSource[]>('/price-sources')).data;
}

export async function setPriceKey(source: PriceSourceType, api_key: string) {
  const url = `/price-sources/${source}`;
  return (await apiClient.put<PriceSource[]>(url, { api_key }, PRICE_TIMEOUT)).data;
}

export async function deletePriceKey(source: PriceSourceType): Promise<void> {
  await apiClient.delete(`/price-sources/${source}`);
}
