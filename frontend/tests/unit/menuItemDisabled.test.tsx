// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { Menu, MenuItem } from '@/ui';

/** #356: a disabled item was greyed out, but announced as available. */

const onSelect = vi.fn();

beforeEach(() => {
  onSelect.mockReset();
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    }
  );
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

function openItem(props: { disabled?: boolean; blocked?: string | null }) {
  render(
    <Menu trigger={<button type="button">Actions</button>} label="Actions">
      <MenuItem onSelect={onSelect} {...props}>
        Duplicate
      </MenuItem>
    </Menu>
  );
  fireEvent.keyDown(screen.getByRole('button', { name: 'Actions' }), { key: 'Enter' });
  return screen.getByRole('menuitem', { name: /^Duplicate/ });
}

it.each([
  ['disabled', { disabled: true }],
  ['blocked', { blocked: 'Connect Splitwise first' }],
  ['disabled and blocked', { disabled: true, blocked: 'Connect Splitwise first' }],
])('a %s item is announced as disabled and does nothing', (_, props) => {
  const item = openItem(props);
  expect(item.getAttribute('aria-disabled')).toBe('true');
  fireEvent.click(item);
  expect(onSelect).not.toHaveBeenCalled();
});

it.each([
  ['no flags', {}],
  ['the flags off', { disabled: false, blocked: null }],
])('an item with %s is available', (_, props) => {
  const item = openItem(props);
  expect(item.getAttribute('aria-disabled')).toBeNull();
  fireEvent.click(item);
  expect(onSelect).toHaveBeenCalledTimes(1);
});
