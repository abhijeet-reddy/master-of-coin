/**
 * An empty member row says "Pick a person" (#288).
 *
 * The rule blocked the save, but its message sits on the row and the dialog only showed
 * the message for the whole list, so pressing the button did nothing at all. These tests
 * mount the real dialog and fake only the HTTP client.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { MemoryRouter } from 'react-router-dom';
import { apiClient } from '@/api/client';
import type { SplitGroup } from '@/api/types';
import { SplitGroupFormDialog } from '@/features/split-groups/components/SplitGroupFormDialog';

const people = [
  { id: 'p1', name: 'Ann' },
  { id: 'p2', name: 'Bob' },
];
const saved = {
  id: 'g1',
  name: 'Trip',
  members: [{ person_id: 'p1', person_name: 'Ann', has_provider_mapping: true }],
} as SplitGroup;

let client: QueryClient;
let post: ReturnType<typeof vi.spyOn>;
let put: ReturnType<typeof vi.spyOn>;

beforeEach(() => {
  // jsdom has neither; the picker's list needs both.
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    }
  );
  Element.prototype.scrollIntoView = () => {};
  vi.spyOn(apiClient, 'get').mockResolvedValue({ data: people, headers: {} } as never);
  post = vi.spyOn(apiClient, 'post').mockResolvedValue({ data: saved } as never);
  put = vi.spyOn(apiClient, 'put').mockResolvedValue({ data: saved } as never);
});

afterEach(() => {
  cleanup();
  client.clear();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

function open(group?: SplitGroup) {
  client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <MemoryRouter>
        <SplitGroupFormDialog open onOpenChange={() => {}} group={group} />
      </MemoryRouter>
    </QueryClientProvider>
  );
}

const press = (name: string) => fireEvent.click(screen.getByRole('button', { name }));
const member = (n: number) => screen.getByRole('combobox', { name: `Member ${n}` });
const isInvalid = (el: HTMLElement) => el.getAttribute('aria-invalid') === 'true';
/** The text of the message the picker points at. */
const messageOf = (el: HTMLElement) =>
  document.getElementById(el.getAttribute('aria-describedby') ?? '')?.textContent;

async function pick(n: number, name: string) {
  fireEvent.click(member(n));
  fireEvent.click(await screen.findByRole('option', { name }));
}

describe('split group dialog with an empty member row (#288)', () => {
  it('names the problem on the row, marks it and moves focus to it', async () => {
    open();
    fireEvent.change(screen.getByLabelText('Name'), { target: { value: 'Trip' } });
    press('Add member');
    expect(isInvalid(member(1))).toBe(false);
    press('Add group');

    expect((await screen.findByRole('alert')).textContent).toBe('Pick a person');
    expect(isInvalid(member(1))).toBe(true);
    expect(messageOf(member(1))).toBe('Pick a person');
    await waitFor(() => expect(document.activeElement).toBe(member(1)));
    expect(post).not.toHaveBeenCalled();
  });

  it('clears the message once a person is picked, and then saves', async () => {
    open();
    fireEvent.change(screen.getByLabelText('Name'), { target: { value: 'Trip' } });
    press('Add member');
    press('Add group');
    await screen.findByRole('alert');

    await pick(1, 'Bob');
    await waitFor(() => expect(screen.queryByRole('alert')).toBeNull());
    expect(isInvalid(member(1))).toBe(false);
    press('Add group');
    await waitFor(() => expect(post).toHaveBeenCalledTimes(1));
    expect(post.mock.calls[0][1]).toEqual({ name: 'Trip', person_ids: ['p2'] });
  });

  it('marks only the empty row when editing, and removing it clears the message', async () => {
    open(saved);
    press('Add member');
    press('Save changes');

    expect(await screen.findAllByRole('alert')).toHaveLength(1);
    expect(isInvalid(member(1))).toBe(false);
    expect(isInvalid(member(2))).toBe(true);
    expect(put).not.toHaveBeenCalled();

    press('Remove member 2');
    await waitFor(() => expect(screen.queryByRole('alert')).toBeNull());
  });
});
