import type { Page } from "@playwright/test";
import { test, expect } from "../../fixtures/test-fixtures";
import {
  collectConsoleErrors,
  expectNoConsoleErrors,
} from "../../helpers/assertions";
import { createCategory, removeCategory } from "../../helpers/categories";
import { createSplitTx } from "../../helpers/people";
import { createPerson, createTx, tag } from "../../helpers/transactions";

/**
 * Badges in the dashboard's Recent activity (#282). A split badge never wrapped, so a long
 * name made the table wider than its panel and pushed every row's amount out of view.
 */

const NAMES = [
  "Maximiliana Featherstonehaugh",
  "Wolfeschlegelsteinhausenbergerdorff",
];

/** The table fits its panel, the amount is in view, and the badge holds all its text. */
async function expectAmountInView(page: Page, title: string, person: string) {
  const panel = page.getByRole("region", {
    name: "Recent activity",
    exact: true,
  });
  const row = panel
    .getByRole("row")
    .filter({ has: page.getByRole("link", { name: title, exact: true }) });
  const badge = row.getByText(`Split ${person}`);
  const amount = row.locator("data").first();
  await expect(badge).toBeVisible();

  // Polled: the rows rise into place.
  await expect(async () => {
    const [p, b, a] = await Promise.all(
      [panel, badge, amount].map(async (l) => (await l.boundingBox())!),
    );
    expect(
      await panel
        .getByRole("table")
        .evaluate((t) => t.scrollWidth - t.parentElement!.clientWidth),
      "the table is wider than its panel",
    ).toBeLessThanOrEqual(0);
    expect(a.x + a.width).toBeLessThanOrEqual(p.x + p.width);
    expect(b.x + b.width).toBeLessThanOrEqual(a.x);
    expect(
      await badge.evaluate((el) =>
        Math.max(
          el.scrollWidth - el.clientWidth,
          el.scrollHeight - el.clientHeight,
        ),
      ),
      "text runs out of the badge",
    ).toBeLessThanOrEqual(0);
  }).toPass({ timeout: 5000 });
}

// At 768 the sidebar leaves the panel almost as narrow as a phone's.
for (const width of [320, 390, 768, 1280]) {
  test(`long split badges keep the amounts in view at ${width}px (#282)`, async ({
    authenticatedPage: page,
  }) => {
    const errors = collectConsoleErrors(page);
    const run = tag("");
    const rows: { title: string; person: string }[] = [];
    for (const [i, name] of NAMES.entries()) {
      const person = await createPerson(page, `${name} ${run}`);
      const title = `Shared ${i} ${run}`;
      await createSplitTx(page, person.id, title, 80, 40);
      rows.push({ title, person: person.name });
    }
    await page.setViewportSize({ width, height: 800 });
    await page.goto("/dashboard");

    for (const { title, person } of rows)
      await expectAmountInView(page, title, person);
    expectNoConsoleErrors(errors);
  });
}

// Nor did a title that is one long word (#414).
for (const width of [320, 390, 768, 1024, 1280, 1440]) {
  test(`a long one-word title keeps the amounts in view at ${width}px (#414)`, async ({
    authenticatedPage: page,
  }) => {
    const errors = collectConsoleErrors(page);
    const run = tag("");
    const person = await createPerson(page, `${NAMES[0]} ${run}`);
    const word = `Donaudampfschifffahrtsgesellschaftskapitaenswitwe${run}`;
    await createTx(page, word, -1034557.88);
    const title = `Shared ${run}`;
    await createSplitTx(page, person.id, title, 80, 40);
    await page.setViewportSize({ width, height: 800 });
    await page.goto("/dashboard");

    await expectAmountInView(page, title, person.name);
    const link = page
      .getByRole("region", { name: "Recent activity", exact: true })
      .getByRole("link", { name: word, exact: true });
    // Shown in full, and never squeezed to a few letters a line.
    expect(
      await link.evaluate((el) => el.scrollWidth - el.clientWidth),
      "the title runs out of its column",
    ).toBeLessThanOrEqual(0);
    expect((await link.boundingBox())!.width).toBeGreaterThanOrEqual(110);
    expectNoConsoleErrors(errors);
  });
}

// The category never wrapped, so a long one beside a split badge did the same (#409). The panel
// shows all five columns at 1280 and 1440, and is just too narrow for them at 1260.
for (const width of [1260, 1280, 1440]) {
  test(`a long category keeps the amounts in view at ${width}px (#409)`, async ({
    authenticatedPage: page,
  }) => {
    const errors = collectConsoleErrors(page);
    const run = tag("");
    const person = await createPerson(page, `${NAMES[0]} ${run}`);
    const names = [
      `Subscriptions and memberships ${run}`,
      `Donaudampfschifffahrtsgesellschaft${run}`,
    ];
    const made: string[] = [];
    try {
      for (const [i, name] of names.entries()) {
        const category = await createCategory(page, name);
        made.push(category.id);
        await createTx(page, `Filed ${i} ${run}`, -1034557.88, {
          category_id: category.id,
        });
      }
      const title = `Shared ${run}`;
      await createSplitTx(page, person.id, title, 80, 40);
      await page.setViewportSize({ width, height: 800 });
      await page.goto("/dashboard");

      await expectAmountInView(page, title, person.name);
      // Still shown in full, not cut off, wherever the column is.
      if (width > 1260)
        for (const name of names) {
          const cell = page
            .getByRole("region", { name: "Recent activity", exact: true })
            .getByRole("cell", { name, exact: true });
          await expect(cell).toBeVisible();
          expect(
            await cell.evaluate((el) => el.scrollWidth - el.clientWidth),
            "the category runs out of its column",
          ).toBeLessThanOrEqual(0);
        }
      expectNoConsoleErrors(errors);
    } finally {
      for (const id of made) await removeCategory(page, id);
    }
  });
}
