/**
 * #166: a `var(--x)` that no stylesheet defines is silently dropped by the browser, so the
 * rule using it does nothing. Every custom property the app reads must be set somewhere.
 */
import { readdirSync, readFileSync } from 'node:fs';
import { join, relative, resolve } from 'node:path';
import { describe, expect, it } from 'vitest';

const SRC = resolve(__dirname, '../../src');

/** Radix sets these on its own elements at runtime. */
const SET_BY_RADIX = /^--radix-/;

const files = readdirSync(SRC, { recursive: true, encoding: 'utf8' })
  .filter((f) => /\.(css|tsx?)$/.test(f))
  .map((f) => {
    const path = join(SRC, f);
    return { name: relative(SRC, path), text: readFileSync(path, 'utf8') };
  })
  .map((f) => ({ ...f, text: f.text.replace(/\/\*[\s\S]*?\*\//g, '') }));

/** `--x: 1px` in CSS, `'--x': 1` in an inline style, `setProperty('--x', …)` in code. */
const defined = new Set(
  files.flatMap(({ text }) =>
    [...text.matchAll(/(--[\w-]+)['"`]?\]?\s*:|setProperty\(\s*['"`](--[\w-]+)/g)].map(
      (m) => m[1] ?? m[2]
    )
  )
);

describe('design tokens', () => {
  it('finds the token sheet', () => {
    expect(defined).toContain('--ink');
    expect(defined).toContain('--s-3');
  });

  it('are all defined where they are used without a fallback', () => {
    const missing = files.flatMap(({ name, text }) =>
      [...text.matchAll(/var\(\s*(--[\w-]+)\s*\)/g)]
        .map((m) => m[1])
        .filter((token) => !defined.has(token) && !SET_BY_RADIX.test(token))
        .map((token) => `${name}: ${token}`)
    );
    expect([...new Set(missing)]).toEqual([]);
  });
});
