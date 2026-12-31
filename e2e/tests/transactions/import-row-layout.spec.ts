import type { Locator } from "@playwright/test";
import { test, expect } from "../../fixtures/test-fixtures";
import { collectConsoleErrors, expectNoConsoleErrors } from "../../helpers/assertions";
import { openReview } from "../../helpers/import";
import { tag } from "../../helpers/transactions";

/** On phones nothing in an import review row covers anything else (#377). Nothing is imported. */

interface Row {
  is_pending?: boolean;
  is_potential_duplicate: boolean;
  duplicate_match?: { confidence: string };
}

/** The parts of a row that overlap each other or stick out of the row, by name. */
const collisions = (row: Locator) =>
  row.evaluate((tr) => {
    const parts = [
      ...tr.querySelectorAll(
        "input, [role=combobox], td:nth-child(6) span > span, td:nth-child(7) button",
      ),
    ].map((el) => ({
      name: el.getAttribute("aria-label") ?? el.textContent,
      box: el.getBoundingClientRect(),
    }));
    const edge = tr.getBoundingClientRect();
    const outside = parts
      .filter(({ box }) => box.left < edge.left - 0.5 || box.right > edge.right + 0.5)
      .map((p) => `${p.name} leaves the row`);
    const overlaps = parts.flatMap((a, i) =>
      parts
        .slice(i + 1)
        .filter(
          (b) =>
            Math.min(a.box.right, b.box.right) - Math.max(a.box.left, b.box.left) > 0.5 &&
            Math.min(a.box.bottom, b.box.bottom) - Math.max(a.box.top, b.box.top) > 0.5,
        )
        .map((b) => `${a.name} covers ${b.name}`),
    );
    return { parts: parts.length, problems: [...outside, ...overlaps] };
  });

test("the date, badges and buttons of a row never overlap on phones", async ({
  authenticatedPage: page,
}) => {
  const errors = collectConsoleErrors(page);
  await page.setViewportSize({ width: 390, height: 844 });
  // Row 2 gets the longest badges a row can have.
  await page.route("**/transactions/import/parse", async (route) => {
    const response = await route.fetch();
    const body = (await response.json()) as { data?: { transactions: Row[] }; transactions?: Row[] };
    const rows = body.data?.transactions ?? body.transactions ?? [];
    Object.assign(rows[1], {
      is_pending: true,
      is_potential_duplicate: true,
      duplicate_match: { confidence: "MEDIUM" },
    });
    await route.fulfill({ response, json: body });
  });
  const run = tag("Fit ");
  const { dialog } = await openReview(page, [`${run} plain`, `${run} badges`]);
  const row = (n: number) =>
    dialog.getByRole("row").filter({ has: page.getByLabel(`Date, row ${n}`) });
  await expect(row(2).getByText("Duplicate medium")).toBeVisible();

  for (const width of [320, 360, 361, 390, 430, 600, 760]) {
    await page.setViewportSize({ width, height: 844 });
    // Tick box aside: date, title, category, amount, two buttons, and one or three badges.
    for (const [n, parts] of [
      [1, 7],
      [2, 9],
    ]) {
      await expect(async () => {
        expect(await collisions(row(n)), `row ${n} at ${width}px`).toEqual({ parts, problems: [] });
      }).toPass({ timeout: 5_000 });
    }
  }

  // The calendar icon at the date's right end is the date's own, not the button's.
  await page.setViewportSize({ width: 390, height: 844 });
  const date = dialog.getByLabel("Date, row 1");
  await date.scrollIntoViewIfNeeded();
  const hit = await date.evaluate((el) => {
    const box = el.getBoundingClientRect();
    return document.elementFromPoint(box.right - 12, box.top + box.height / 2) === el;
  });
  expect(hit).toBe(true);
  await date.fill("2026-01-15");
  await dialog.getByRole("button", { name: "Transfer, row 1" }).click();
  await expect(dialog.getByRole("group", { name: "Other side of the transfer, row 1" })).toBeVisible();
  await expect(date).toHaveValue("2026-01-15");
  expectNoConsoleErrors(errors);
});
