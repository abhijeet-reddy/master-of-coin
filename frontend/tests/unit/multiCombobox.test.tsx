// @vitest-environment jsdom
import { act, useState } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { MultiCombobox } from '@/ui';

/** The budget form's picker (#39): several options, and a first row that means everything. */

const OPTIONS = [
  { value: 'c1', label: 'Food' },
  { value: 'c2', label: 'Fuel' },
  { value: 'c3', label: 'Fun' },
];

let root: Root;
let host: HTMLDivElement;
const onChange = vi.fn();

function Harness({ initial }: { initial: string[] }) {
  const [value, setValue] = useState(initial);
  return (
    <MultiCombobox
      value={value}
      onChange={(v) => {
        onChange(v);
        setValue(v);
      }}
      options={OPTIONS}
      allLabel="All spending"
      aria-label="Categories"
    />
  );
}

const trigger = () => host.querySelector<HTMLButtonElement>('[role="combobox"]')!;
const rows = () => [...document.querySelectorAll<HTMLElement>('[role="option"]')];
const picked = () =>
  rows()
    .filter((r) => r.getAttribute('aria-checked') === 'true')
    .map((r) => r.textContent);
const click = (el: HTMLElement) => act(async () => el.click());
const pick = (label: string) => click(rows().find((r) => r.textContent === label)!);

async function mount(initial: string[]) {
  await act(async () => root.render(<Harness initial={initial} />));
  await click(trigger());
}

beforeEach(() => {
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    }
  );
  Element.prototype.scrollIntoView = vi.fn();
  onChange.mockClear();
  host = document.body.appendChild(document.createElement('div'));
  root = createRoot(host);
});

afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
});

describe('MultiCombobox', () => {
  it('stays open while several are picked, and says what is picked', async () => {
    await mount([]);
    expect(trigger().textContent).toBe('All spending');
    expect(picked()).toEqual(['All spending']);
    await pick('Fuel');
    await pick('Food');
    expect(onChange).toHaveBeenLastCalledWith(['c2', 'c1']);
    expect(picked()).toEqual(['Food', 'Fuel']);
    expect(trigger().textContent).toContain('Food, Fuel');
  });

  it('unpicks a row, and the first row clears everything', async () => {
    await mount(['c1', 'c2', 'c3']);
    await pick('Fuel');
    expect(onChange).toHaveBeenLastCalledWith(['c1', 'c3']);
    await pick('All spending');
    expect(onChange).toHaveBeenLastCalledWith([]);
    expect(picked()).toEqual(['All spending']);
  });
});
