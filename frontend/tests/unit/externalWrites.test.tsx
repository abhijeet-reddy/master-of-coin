/**
 * Confirming writes outside Master of Coin (#114): the client asks on every write, and what
 * the server lists has to be confirmed before the request is sent again.
 */
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { AxiosError, type InternalAxiosRequestConfig } from 'axios';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { apiClient, ApiError } from '@/api/client';
import type { ExternalWrite } from '@/api/types/externalWrites';
import { ConfirmExternalWrites } from '@/app/ConfirmExternalWrites';
import { PreferencesProvider } from '@/lib/preferences';
import { toastFailure } from '@/lib/toastFailure';
import { TooltipProvider } from '@/ui';
import { toastStore } from '@/ui/toastStore';

const update: ExternalWrite = {
  action: 'update',
  summary: 'Update “Dinner” on Splitwise',
  currency: 'EUR',
  expense_url: 'https://www.splitwise.com/expenses/1',
  changes: [{ field: 'total', before: '30.00', after: '45.00' }],
  people: [
    { name: 'Arya', owes_before: '10.00', owes_after: '15.00', change: '5.00' },
    { name: 'Bran', owes_before: '-4.00', owes_after: '0', change: '4.00' },
  ],
};
const write = (over: Partial<ExternalWrite>): ExternalWrite => ({
  action: 'delete',
  summary: 'Delete “Taxi” from Splitwise',
  changes: [],
  people: [],
  ...over,
});

/** Answers 428 with `lists[url]` until the request carries the confirmation. */
let lists: Record<string, ExternalWrite[]> = {};
const sent: { method?: string; url?: string; header: unknown; data: unknown }[] = [];
const adapter = (config: InternalAxiosRequestConfig) => {
  const header = config.headers.get('X-External-Writes');
  sent.push({ method: config.method, url: config.url, header, data: config.data });
  const answer = (status: number, data: unknown) => ({
    status,
    data,
    statusText: '',
    headers: {},
    config,
  });
  const writes = lists[config.url ?? ''];
  if (header === 'ask' && writes) {
    const response = answer(428, { error: 'x', writes, confirm_with: `confirmed ${config.url}` });
    return Promise.reject(new AxiosError('428', 'ERR_BAD_REQUEST', config, null, response));
  }
  return Promise.resolve(answer(200, { ok: config.url }));
};

const original = apiClient.defaults.adapter;
beforeEach(() => {
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    }
  );
  apiClient.defaults.adapter = adapter;
  lists = {};
  sent.length = 0;
  render(
    <PreferencesProvider prefs={undefined}>
      <TooltipProvider>
        <ConfirmExternalWrites />
      </TooltipProvider>
    </PreferencesProvider>
  );
});
afterEach(() => {
  cleanup();
  apiClient.defaults.adapter = original;
  vi.unstubAllGlobals();
});

const dialog = () => screen.findByRole('dialog', { name: 'Confirm outside changes' });
const press = (name: string) => fireEvent.click(screen.getByRole('button', { name }));

describe('asking', () => {
  it('asks on every write and on no read', async () => {
    await apiClient.get('/a');
    await apiClient.post('/b', { x: 1 });
    await apiClient.put('/c', {});
    await apiClient.patch('/d', {});
    await apiClient.delete('/e');
    expect(sent.map((s) => s.header ?? null)).toEqual([null, 'ask', 'ask', 'ask', 'ask']);
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  // A second HTTP client would write without asking.
  it('is done by the only HTTP client in the app', () => {
    const found = readdirSync('src', { recursive: true, encoding: 'utf8' })
      .filter((f) => /\.tsx?$/.test(f))
      .filter((f) =>
        /axios\.(create|post|put|patch|delete|request)\(|\bfetch\(|XMLHttpRequest|sendBeacon/.test(
          readFileSync(join('src', f), 'utf8')
        )
      );
    expect(found).toEqual([join('api', 'client.ts')]);
  });
});

describe('confirming', () => {
  it('shows what changes, then sends the same request with the confirmation', async () => {
    lists = { '/transactions/1': [update] };
    const saving = apiClient.put('/transactions/1', { amount: -45 }, { params: { a: 1 } });

    const box = within(await dialog());
    expect(box.getByText('Update “Dinner” on Splitwise')).toBeTruthy();
    const rows = box.getAllByRole('row').map((r) => r.textContent);
    expect(rows).toEqual([
      'PersonOwes nowAfterChange',
      'Arya€10.00€15.00+€5.00',
      'Branis owed €4.00€0.00+€4.00',
    ]);
    expect(sent).toHaveLength(1);

    press('Update expense');
    expect((await saving).data).toEqual({ ok: '/transactions/1' });
    expect(sent).toHaveLength(2);
    expect(sent[1]).toEqual({ ...sent[0], header: 'confirmed /transactions/1' });
    expect(sent[1].data).toBe('{"amount":-45}');
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
  });

  it('sends nothing more when declined, and does not report it as a failure', async () => {
    lists = { '/transactions/1': [write({})] };
    const deleting = apiClient.delete('/transactions/1').catch((e: unknown) => e);
    await dialog();
    press('Cancel');

    const error = await deleting;
    expect(error).toBeInstanceOf(ApiError);
    expect((error as ApiError).isDeclined).toBe(true);
    expect(sent).toHaveLength(1);
    const toasts = toastStore.getSnapshot().length;
    toastFailure('Could not delete', error);
    expect(toastStore.getSnapshot()).toHaveLength(toasts);
  });

  it('puts requests sent together in one dialog', async () => {
    lists = { '/1': [write({ summary: 'One' })], '/2': [write({ summary: 'Two' })] };
    const all = Promise.all([apiClient.post('/1'), apiClient.post('/quiet'), apiClient.post('/2')]);
    const box = within(await dialog());
    expect(box.getAllByRole('heading', { level: 3 }).map((h) => h.textContent)).toEqual([
      'One',
      'Two',
    ]);
    press('Confirm 2 changes');
    expect((await all).map((r) => (r.data as { ok: string }).ok)).toEqual(['/1', '/quiet', '/2']);
  });

  // The same figures in another currency are a change, with no difference to show (#343).
  it('shows each amount in its own currency when the currency changes', async () => {
    const people = [{ name: 'Arya', owes_before: '50.00', owes_after: '50.00', change: null }];
    const changes: ExternalWrite['changes'] = [
      { field: 'total', before: '100.00', after: '100.00' },
    ];
    lists = {
      '/1': [write({ action: 'update', currency: 'EUR', currency_before: 'USD', changes, people })],
    };
    const saving = apiClient.post('/1').catch(() => undefined);
    const box = within(await dialog());
    expect(box.getByRole('definition').textContent).toBe('from $100.00to €100.00');
    expect(box.getAllByRole('row').map((r) => r.textContent)).toEqual([
      'PersonOwes nowAfter',
      'Arya$50.00€50.00',
    ]);
    press('Cancel');
    await saving;
  });

  it('says so when nobody owes more or less', async () => {
    const people = [{ name: 'Arya', owes_before: '5.00', owes_after: '5.00', change: '0' }];
    lists = { '/1': [write({ action: 'update', people })] };
    const saving = apiClient.post('/1').catch(() => undefined);
    const box = within(await dialog());
    expect(box.getByText('What people owe stays the same.')).toBeTruthy();
    expect(box.queryByRole('table')).toBeNull();
    press('Cancel');
    await saving;
  });
});
