/**
 * Ignoring drift items (#41): pick them in the report, leave them out of it and of the sync
 * wizard, and take it back. The real panel and hook run here; only the HTTP client is faked.
 */
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import React from 'react';
import { MemoryRouter } from 'react-router-dom';
import { apiClient } from '@/api/client';
import { JobStatus, JobType, type DriftItemRef, type DriftReport } from '@/api/types';
import { hasSyncable, openReport } from '@/features/jobs/lib/driftModel';
import { jobSummaryText } from '@/features/jobs/lib/jobModel';
import { toast, TooltipProvider } from '@/ui';

vi.mock('@/lib/preferences', () => ({
  usePreferences: () => ({
    prefs: { default_currency: 'EUR' },
    fmt: { date: (d: string) => d, money: (n: number) => String(n) },
  }),
}));

const { DriftReportPanel } = await import('@/features/jobs/components/DriftReportPanel');
const { jobReportKey, useJobReport } = await import('@/features/jobs/hooks/useJobQueries');

const local = (id: string, title: string) => ({
  transaction_id: id,
  transaction_title: title,
  transaction_date: '2026-12-01',
});
const abroad = (id: string, provider: string, description: string) => ({
  external_expense_id: id,
  provider_type: provider,
  description,
  cost: '30.0',
  currency_code: 'EUR',
  date: '2026-12-02',
  users: [],
});

const make = () =>
  ({
    summary: {
      total_local: 9,
      total_external: 9,
      synced: 6,
      drifted: 2,
      missing_on_external: 1,
      missing_on_local: 2,
    },
    drifted: ['Dinner', 'Hotel'].map((title, i) => ({
      ...local(`t${i}`, title),
      local_amount: '-100.00',
      external_expense_id: `${i}`,
      external_description: title,
      external_cost: '100.0',
      external_date: '2026-12-01',
      local_splits: [],
      external_splits: [],
      provider_type: 'splitwise',
    })),
    missing_on_external: [{ ...local('t9', 'Taxi'), amount: '-40.00', splits: [] }],
    // The same id on both providers.
    missing_on_local: [
      abroad('900', 'splitwise', 'Groceries'),
      abroad('900', 'splitpro', 'Concert'),
    ],
  }) as unknown as DriftReport;

/** What the server answers for the report now. */
let server: DriftReport;
let puts: { ignored: boolean; items: DriftItemRef[] }[];
const told = vi.fn();

function answer(change: { ignored: boolean; items: DriftItemRef[] }) {
  const all = [...server.drifted, ...server.missing_on_external, ...server.missing_on_local];
  for (const ref of change.items) {
    const hit = all.find((i) =>
      Object.entries(ref).every(([k, v]) => (i as unknown as Record<string, unknown>)[k] === v)
    );
    hit!.ignored = change.ignored;
  }
  const open = openReport(server);
  server.summary = {
    ...server.summary,
    drifted: open.drifted.length,
    missing_on_external: open.missing_on_external.length,
    missing_on_local: open.missing_on_local.length,
    ignored: all.filter((i) => i.ignored).length,
  };
}

function Page() {
  const q = useJobReport(JobType.DRIFT_DETECTION, 'j1', true);
  return q.data ? <DriftReportPanel jobId="j1" report={q.data} /> : null;
}

function show() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  client.setQueryData(jobReportKey(JobType.DRIFT_DETECTION, 'j1'), structuredClone(server));
  render(
    <QueryClientProvider client={client}>
      <TooltipProvider>
        <MemoryRouter>
          <Page />
        </MemoryRouter>
      </TooltipProvider>
    </QueryClientProvider>
  );
}

const tab = (name: RegExp) => screen.getByRole('tab', { name });
const openTab = (name: RegExp) => fireEvent.mouseDown(tab(name), { button: 0 });
const tick = (name: string) => fireEvent.click(screen.getByRole('checkbox', { name }));
const press = (name: string) => fireEvent.click(screen.getByRole('button', { name }));

beforeEach(() => {
  server = make();
  puts = [];
  const job = () => ({ data: { job_id: 'j1', result: structuredClone(server) } });
  vi.spyOn(apiClient, 'get').mockImplementation(() => Promise.resolve(job()));
  vi.spyOn(apiClient, 'put').mockImplementation((_url, body) => {
    puts.push(body as (typeof puts)[number]);
    answer(body as (typeof puts)[number]);
    return Promise.resolve(job());
  });
  vi.spyOn(toast, 'success').mockImplementation(told);
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  told.mockReset();
});

it('ignores the picked item, moves it to Ignored and takes it back with Undo', async () => {
  show();
  const ignore = screen.getByRole<HTMLButtonElement>('button', { name: 'Ignore selected' });
  expect(ignore.disabled).toBe(true);
  tick('Select Dinner');
  press('Ignore 1');

  await waitFor(() => expect(screen.queryByText('Dinner')).toBeNull());
  expect(puts).toEqual([
    { ignored: true, items: [{ transaction_id: 't0', provider_type: 'splitwise' }] },
  ]);
  expect(tab(/^Drifted/).textContent).toBe('Drifted1');
  expect(tab(/^Ignored/).textContent).toBe('Ignored1');
  // Focus stays with the list rather than falling back to the page.
  expect(document.activeElement).toBe(screen.getByRole('group', { name: 'Drifted' }));

  const [title, rest] = told.mock.calls[0] as [string, { action: { onClick: () => void } }];
  expect(title).toBe('Ignored: Dinner');
  rest.action.onClick();
  await screen.findByText('Dinner');
  expect(puts[1]).toEqual({
    ignored: false,
    items: [{ transaction_id: 't0', provider_type: 'splitwise' }],
  });
  expect((told.mock.calls[1] as [string, { action?: object }])[1].action).toBeUndefined();
});

it('ignores a whole group at once, and says where it went', async () => {
  show();
  openTab(/^Missing locally/);
  tick('Select all (0/2)');
  press('Ignore 2');
  await screen.findByText('Nothing left here. The rest is under Ignored.');
  expect(puts[0].items).toEqual([
    { external_expense_id: '900', provider_type: 'splitwise' },
    { external_expense_id: '900', provider_type: 'splitpro' },
  ]);

  openTab(/^Ignored/);
  const list = screen.getByRole('list', { name: 'Ignored' });
  expect(within(list).getAllByText('Missing locally')).toHaveLength(2);
  tick('Select Concert');
  press('Stop ignoring 1');
  await waitFor(() => expect(within(list).queryByText('Concert')).toBeNull());
  expect(puts[1]).toEqual({
    ignored: false,
    items: [{ external_expense_id: '900', provider_type: 'splitpro' }],
  });
});

it('keeps a selection while another tab is open', () => {
  show();
  tick('Select Hotel');
  openTab(/^Missing on provider/);
  expect(screen.getByRole('button', { name: 'Ignore selected' })).toBeTruthy();
  openTab(/^Drifted/);
  expect(screen.getByRole('button', { name: 'Ignore 1' })).toBeTruthy();
});

it('keeps the selection when the server refuses', async () => {
  vi.spyOn(apiClient, 'put').mockRejectedValue(new Error('down'));
  const failed = vi.spyOn(toast, 'error').mockReturnValue(1);
  show();
  tick('Select Dinner');
  press('Ignore 1');
  await waitFor(() => expect(failed).toHaveBeenCalledTimes(1));
  expect(failed.mock.calls[0][0]).toBe('Could not ignore');
  expect(screen.getByText('Dinner')).toBeTruthy();
  await waitFor(() =>
    expect(screen.getByRole<HTMLButtonElement>('button', { name: 'Ignore 1' }).disabled).toBe(false)
  );
});

it('leaves ignored items out of the sync wizard', () => {
  const report = make();
  report.drifted[0].ignored = true;
  expect(openReport(report).drifted.map((d) => d.transaction_title)).toEqual(['Hotel']);
  for (const i of [...report.drifted, ...report.missing_on_external, ...report.missing_on_local])
    i.ignored = true;
  expect(hasSyncable(openReport(report))).toBe(false);
});

it('counts ignored items in the job history, once there are any', () => {
  const job = { job_type: JobType.DRIFT_DETECTION, status: JobStatus.COMPLETED, error: undefined };
  const summary = { synced: 6, drifted: 0 };
  expect(jobSummaryText({ ...job, summary: { ...summary, ignored: 2 } })).toBe(
    '6 synced, 0 drifted, 2 ignored'
  );
  expect(jobSummaryText({ ...job, summary: { ...summary, ignored: 0 } })).toBe(
    '6 synced, 0 drifted'
  );
});

it('leaves the user out of the people on an expense missing locally (#354)', () => {
  const person = (id: string, first_name: string, last_name: string) => ({
    external_user_id: id,
    first_name,
    last_name,
    owed_share: '15.0',
    paid_share: '0.0',
  });
  const me = person('1', 'Local', 'Payer');
  const arya = person('2', 'Arya', 'Stark');
  const [groceries, concert] = server.missing_on_local;
  server.missing_on_local = [
    { ...groceries, users: [me, arya, person('3', 'Bran', '')], own_external_user_id: '1' },
    { ...concert, users: [me], own_external_user_id: '1' },
    // An older report does not say who the user is.
    { ...groceries, external_expense_id: '901', users: [me, arya] },
  ];
  show();
  openTab(/^Missing locally/);
  const list = screen.getByRole('list', { name: 'Missing locally' });
  const [first, alone, older] = within(list).getAllByRole('listitem');
  expect(within(first).getByText('With Arya Stark, Bran')).toBeTruthy();
  expect(within(alone).queryByText(/With/)).toBeNull();
  expect(within(older).getByText('With Local Payer, Arya Stark')).toBeTruthy();
});

it('lists a transaction once for each of its providers, and ignores only the picked one (#340)', async () => {
  const [dinner] = server.drifted;
  const [taxi] = server.missing_on_external;
  server.drifted = [dinner, { ...dinner, provider_type: 'splitpro' }];
  server.missing_on_external = [{ ...taxi, provider_type: 'splitpro' }];
  show();
  tick('Select Dinner (SplitPro)');
  press('Ignore 1');
  await waitFor(() => expect(screen.getAllByText('Dinner')).toHaveLength(1));
  expect(puts[0].items).toEqual([{ transaction_id: 't0', provider_type: 'splitpro' }]);
  expect(told.mock.calls[0][0]).toBe('Ignored: Dinner (SplitPro)');

  // It names the provider the transaction is missing on.
  openTab(/^Missing on provider/);
  const list = screen.getByRole('list', { name: 'Missing on provider' });
  expect(within(list).getByText('SplitPro')).toBeTruthy();
});
