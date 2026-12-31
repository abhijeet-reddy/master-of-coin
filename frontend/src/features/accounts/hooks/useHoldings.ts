/** Reads and writes of accounts valued by units. */
import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { useEffect, useRef, useState } from 'react';
import {
  addHolding,
  changeHolding,
  getHoldings,
  getInstrumentPrice,
  getValueHistory,
  previewValue,
  refreshPrices,
  removeHolding,
  searchInstruments,
  setHoldingPrice,
  setValueMethod,
  type ValuePreviewParams,
} from '@/api/holdings';
import { toApiError } from '@/api/client';
import { keys } from '@/api/keys';
import {
  ValueMethod,
  type Account,
  type AccountHoldings,
  type AddHoldingRequest,
  type HoldingChangeRequest,
  type InstrumentMatch,
  type StartUnitsRequest,
} from '@/api/types';
import { toastFailure } from '@/lib/toastFailure';
import { toast } from '@/ui';
import { isPositiveUnits, needsPrice, isCash, type HoldingValues } from '../forms/holdingForm';
import { refreshOutcome } from '../lib/unitsModel';
import { refreshAccounts } from './useAccountMutations';
import { HISTORY_DAYS } from './useAccountQueries';

export const useHoldings = (accountId: string) =>
  useQuery({ queryKey: keys.accounts.holdings(accountId), queryFn: () => getHoldings(accountId) });

export const useValueHistory = (accountId: string) =>
  useQuery({
    queryKey: keys.accounts.valueHistory(accountId, HISTORY_DAYS),
    queryFn: () => getValueHistory(accountId, HISTORY_DAYS),
  });

/** Every write answers with the holdings as they are now. */
function useHoldingWrite<V>(accountId: string, write: (v: V) => Promise<AccountHoldings>) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: write,
    onSuccess: (now) => {
      qc.setQueryData(keys.accounts.holdings(accountId), now);
      refreshAccounts(qc);
    },
  });
}

export const useStartUnits = (account: Account) =>
  useHoldingWrite(account.id, (units: StartUnitsRequest) =>
    setValueMethod(account.id, { method: ValueMethod.Units, units })
  );

export const useStopUnits = (account: Account) =>
  useHoldingWrite(account.id, () => setValueMethod(account.id, { method: ValueMethod.Ledger }));

export const useAddHolding = (accountId: string) =>
  useHoldingWrite(accountId, (body: AddHoldingRequest) => addHolding(accountId, body));

export const useChangeHolding = (accountId: string) =>
  useHoldingWrite(accountId, (body: HoldingChangeRequest) => changeHolding(accountId, body));

export const useRemoveHolding = (accountId: string) =>
  useHoldingWrite(accountId, (holdingId: string) => removeHolding(holdingId));

export const useSetPrice = (accountId: string, holdingId: string) =>
  useHoldingWrite(accountId, (price: string) => setHoldingPrice(holdingId, price));

export function useRefreshPrices(account: Account) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: () => refreshPrices(account.id),
    onSuccess: (report) => {
      refreshAccounts(qc);
      const { ok, title, description } = refreshOutcome(report);
      (ok ? toast.success : toast.error)(title, { description });
    },
    onError: (e) => toastFailure("Couldn't refresh the prices", e),
  });
}

/** Search on request only: each one uses one of the user's daily lookups. */
export const useInstrumentSearch = () => useMutation({ mutationFn: searchInstruments });

/** Pick an instrument and ask for its price. The answer to an earlier pick is dropped. */
export function usePickInstrument(patch: (p: Partial<HoldingValues>) => void) {
  const latest = useRef<InstrumentMatch | null>(null);
  return (instrument: InstrumentMatch | null) => {
    latest.current = instrument;
    patch({ instrument, quote: null, price: '' });
    if (!instrument) return;
    void getInstrumentPrice(instrument)
      .catch((e: unknown) => ({
        price: null,
        price_currency: instrument.price_currency as never,
        day: null,
        source: null,
        problem: toApiError(e).message,
      }))
      .then((quote) => {
        if (latest.current === instrument) patch({ quote });
      });
  };
}

function useSettled<T>(value: T, key: string): T {
  const [out, setOut] = useState({ value, key });
  useEffect(() => {
    const t = window.setTimeout(() => setOut({ value, key }), 300);
    return () => window.clearTimeout(t);
    // The key stands for the value.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key]);
  return out.value;
}

/** What the typed units and cash add up to, worked out by the server. */
export function useValuePreview(v: HoldingValues, currency: string) {
  const price = needsPrice(v) ? v.price.trim() : v.quote?.price;
  const usable =
    v.quote &&
    price &&
    isPositiveUnits(price) &&
    isPositiveUnits(v.units) &&
    (!v.cash.trim() || isCash(v.cash));
  const params: ValuePreviewParams | null = usable
    ? {
        units: v.units.trim(),
        price,
        price_currency: v.quote!.price_currency,
        ...(v.cash.trim() ? { cash: v.cash.trim() } : {}),
        currency,
      }
    : null;
  const settled = useSettled(params, JSON.stringify(params));
  const query = useQuery({
    queryKey: keys.valuePreview(settled ?? {}),
    queryFn: () => previewValue(settled!),
    enabled: !!settled,
    placeholderData: keepPreviousData,
    retry: false,
  });
  return params ? { price: price as string, query } : null;
}
