/**
 * #124: a create that timed out may already be saved.
 *
 * - The message must not advise a blind retry for a write whose outcome is unknown.
 * - Saving the same body again must resend the same Idempotency-Key, so the server can
 *   answer with the row it already made instead of storing a duplicate.
 */
import { afterEach, describe, expect, it, vi } from 'vitest';
import { act, renderHook } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { AxiosError, type AxiosAdapter, type InternalAxiosRequestConfig } from 'axios';
import React from 'react';
import { ApiError, ApiErrorKind, WRITE_TIMEOUT_MESSAGE, apiClient, toApiError } from '@/api/client';
import { keyForAttempt, newIdempotencyKey } from '@/api/idempotency';
import { useSaveTransaction } from '@/features/transactions/hooks/useTxMutations';
import type { CreateTransactionRequest } from '@/api/types';

vi.mock('@/ui', () => ({ toast: { success: vi.fn(), error: vi.fn(), info: vi.fn() } }));

const originalAdapter = apiClient.defaults.adapter;
afterEach(() => {
  apiClient.defaults.adapter = originalAdapter;
});

const timeoutFor = (config: InternalAxiosRequestConfig) =>
  new AxiosError('timeout of 10000ms exceeded', 'ECONNABORTED', config);

/** Route every request through `handle`, recording the Idempotency-Key each carried. */
function fakeServer(handle: (call: number, config: InternalAxiosRequestConfig) => unknown) {
  const keys: (string | undefined)[] = [];
  const adapter: AxiosAdapter = async (config) => {
    keys.push(config.headers?.['Idempotency-Key'] as string | undefined);
    const outcome = handle(keys.length, config);
    if (outcome instanceof Error) throw outcome;
    return { data: outcome, status: 201, statusText: 'Created', headers: {}, config };
  };
  apiClient.defaults.adapter = adapter;
  return keys;
}

async function caught(p: Promise<unknown>): Promise<ApiError> {
  try {
    await p;
  } catch (e) {
    return toApiError(e);
  }
  throw new Error('expected the request to fail');
}

describe('timeout copy (#124)', () => {
  it('does not tell the user to retry a write that timed out', async () => {
    fakeServer((_, config) => timeoutFor(config));
    const e = await caught(apiClient.post('/transactions', {}));
    expect(e.kind).toBe(ApiErrorKind.Timeout);
    expect(e.message).toBe(WRITE_TIMEOUT_MESSAGE);
    expect(e.message).not.toMatch(/try again\.?$/i);
    expect(e.outcomeUnknown).toBe(true);
  });

  it.each(['put', 'patch', 'delete'] as const)('treats a %s timeout as unconfirmed', async (m) => {
    fakeServer((_, config) => timeoutFor(config));
    const e = await caught(apiClient[m]('/transactions/1'));
    expect(e.outcomeUnknown).toBe(true);
  });

  it('still offers a retry for a read, which cannot duplicate anything', async () => {
    fakeServer((_, config) => timeoutFor(config));
    const e = await caught(apiClient.get('/transactions'));
    expect(e.kind).toBe(ApiErrorKind.Timeout);
    expect(e.message).toMatch(/Try again\./);
    expect(e.outcomeUnknown).toBe(false);
  });

  it('keeps a timeout and a network failure apart', async () => {
    fakeServer((_, config) => new AxiosError('Network Error', 'ERR_NETWORK', config));
    const network = await caught(apiClient.post('/transactions', {}));
    expect(network.isNetwork).toBe(true);
    expect(network.outcomeUnknown).toBe(false);

    fakeServer((_, config) => timeoutFor(config));
    const timeout = await caught(apiClient.post('/transactions', {}));
    expect(timeout.isNetwork).toBe(false);
  });
});

describe('keyForAttempt', () => {
  it('reuses the key for an unchanged body and issues a new one for a changed body', () => {
    let n = 0;
    const next = () => `k${++n}`;
    const first = keyForAttempt(null, { amount: -1 }, next);
    expect(keyForAttempt(first, { amount: -1 }, next).key).toBe('k1');
    expect(keyForAttempt(first, { amount: -2 }, next).key).toBe('k2');
  });

  it('makes 32-hex-digit keys that differ', () => {
    const a = newIdempotencyKey();
    expect(a).toMatch(/^[0-9a-f]{32}$/);
    expect(newIdempotencyKey()).not.toBe(a);
  });
});

describe('useSaveTransaction create (#124)', () => {
  const body: CreateTransactionRequest = {
    account_id: 'a1',
    title: 'Groceries',
    amount: -1.5,
    date: '2026-12-22T05:53:47Z',
    splits: [],
  } as unknown as CreateTransactionRequest;

  function renderSave() {
    const qc = new QueryClient({ defaultOptions: { mutations: { retry: false } } });
    const wrapper = ({ children }: { children: React.ReactNode }) =>
      React.createElement(QueryClientProvider, { client: qc }, children);
    return renderHook(() => useSaveTransaction(), { wrapper }).result;
  }

  it('resends the same key after a timeout, and a fresh one for the next create', async () => {
    const keys = fakeServer((call, config) =>
      call === 1 ? timeoutFor(config) : { id: `t${call}`, title: 'Groceries' }
    );
    const save = renderSave();

    await act(async () => {
      await expect(save.current.mutateAsync({ kind: 'create', body })).rejects.toBeTruthy();
    });
    await act(async () => {
      await save.current.mutateAsync({ kind: 'create', body });
    });
    await act(async () => {
      await save.current.mutateAsync({ kind: 'create', body });
    });

    expect(keys[0]).toMatch(/^[0-9a-f]{32}$/);
    expect(keys[1]).toBe(keys[0]);
    expect(keys[2]).not.toBe(keys[0]);
  });

  it('uses a new key when the body changed after the timeout', async () => {
    const keys = fakeServer((call, config) =>
      call === 1 ? timeoutFor(config) : { id: 't2', title: 'Groceries' }
    );
    const save = renderSave();

    await act(async () => {
      await expect(save.current.mutateAsync({ kind: 'create', body })).rejects.toBeTruthy();
    });
    await act(async () => {
      await save.current.mutateAsync({ kind: 'create', body: { ...body, amount: -2.5 } });
    });

    expect(keys[1]).not.toBe(keys[0]);
  });
});
