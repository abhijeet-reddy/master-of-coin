/**
 * A hero figure is sized by the length of its text (#222). The layout itself is covered by
 * e2e/tests/accounts/total-panel.spec.ts; this pins the length it is given.
 */

import { afterEach, describe, expect, it } from 'vitest';
import { cleanup, render } from '@testing-library/react';
import React from 'react';
import { Money, MoneySize } from '@/ui';

afterEach(cleanup);

const figure = (container: HTMLElement) => container.querySelector('data') as HTMLElement;
const chars = (el: HTMLElement) => el.style.getPropertyValue('--chars');

describe('hero figure length (#222)', () => {
  it('uses the final text from the first frame, while the figure still reads zero', () => {
    const { container } = render(<Money amount={-1234557.89} size={MoneySize.Hero} />);
    expect(figure(container).textContent).toBe('€0.00');
    expect(chars(figure(container))).toBe(String('-€1,234,557.89'.length));
  });

  it('keeps room for the old text while it counts down to a shorter one', () => {
    // Reduced motion shows the first figure at rest; the change after it then animates.
    document.documentElement.classList.add('rm');
    const { container, rerender } = render(<Money amount={1234557.89} size={MoneySize.Hero} />);
    document.documentElement.classList.remove('rm');
    rerender(<Money amount={999.5} size={MoneySize.Hero} />);
    expect(figure(container).textContent).toBe('€1,234,557.89');
    expect(chars(figure(container))).toBe(String('€1,234,557.89'.length));
  });

  it('leaves the other sizes alone', () => {
    const { container } = render(<Money amount={1234557.89} size={MoneySize.Medium} />);
    expect(chars(figure(container))).toBe('');
  });
});
