import type { Page } from "@playwright/test";
import { test, expect } from "../../fixtures/test-fixtures";
import {
  collectConsoleErrors,
  expectNoConsoleErrors,
} from "../../helpers/assertions";
import { createSplitTx, openPerson } from "../../helpers/people";
import {
  createPerson,
  ledger,
  openLedger,
  rowButton,
  tag,
} from "../../helpers/transactions";

/**
 * Badges in a ledger row (#276). A split badge never wrapped or shrank, so a long
 * amount or name ran under the row's own amount and out of the row.
 */

const TOTAL = 1034557.89;
const FIGURE = "1,034,557.89";

/** The badge is inside its row, all its text is inside it, and it clears the row's amount. */
async function expectBadgeClear(page: Page, title: string, person: string) {
  const row = rowButton(page, title).locator("xpath=../..");
  // The badge's figure comes before the row's own amount.
  const [share, amount] = [0, 1].map((i) =>
    row.locator("data").filter({ hasText: FIGURE }).nth(i),
  );
  const badge = share.locator("xpath=../..");
  await expect(badge).toContainText(person);
  await expect(amount).toBeVisible();

  // Polled: the rows rise into place.
  await expect(async () => {
    const [r, b, s, a] = await Promise.all(
      [row, badge, share, amount].map(async (l) => (await l.boundingBox())!),
    );
    expect(b.x + b.width).toBeLessThanOrEqual(r.x + r.width);
    expect(s.x + s.width).toBeLessThanOrEqual(b.x + b.width);
    expect(s.y + s.height).toBeLessThanOrEqual(b.y + b.height + 1);
    expect(a.x + a.width).toBeLessThanOrEqual(r.x + r.width);
    expect(
      await badge.evaluate((el) => el.scrollWidth - el.clientWidth),
    ).toBeLessThanOrEqual(0);
    const beside = b.x + b.width <= a.x;
    const below = b.y >= a.y + a.height;
    expect(beside || below, "the badge overlaps the amount").toBe(true);
  }).toPass({ timeout: 5000 });
  return { badge };
}

// At 768 and 961 the sidebar, then the filter rail, leave the list as narrow as a phone's.
for (const width of [320, 390, 768, 961, 1280]) {
  test(`a split badge clears the row's amount at ${width}px (#276)`, async ({
    authenticatedPage: page,
  }) => {
    const errors = collectConsoleErrors(page);
    const run = tag("");
    const short = await createPerson(page, `Ben ${run}`);
    const long = await createPerson(
      page,
      `Maximiliana Wolfeschlegelsteinhausenbergerdorff ${run}`,
    );
    await createSplitTx(page, short.id, `Short ${run}`, TOTAL, TOTAL);
    await createSplitTx(page, long.id, `Long ${run}`, TOTAL, TOTAL);
    await page.setViewportSize({ width, height: 800 });
    await openLedger(page, `q=${run}`);

    await expectBadgeClear(page, `Long ${run}`, long.name);
    const { badge } = await expectBadgeClear(page, `Short ${run}`, short.name);

    // The badge is still part of the row: clicking it opens the transaction.
    await badge.evaluate((el) => el.scrollIntoView({ block: "center" }));
    const b = (await badge.boundingBox())!;
    await page.mouse.click(b.x + 20, b.y + b.height / 2);
    await expect(
      page.getByRole("dialog").getByRole("heading", { name: `Short ${run}` }),
    ).toBeVisible();
    expectNoConsoleErrors(errors);
  });
}

test("a split badge clears the row's amount on a person's page (#276)", async ({
  authenticatedPage: page,
}) => {
  const run = tag("");
  const person = await createPerson(page, `Ben ${run}`);
  await createSplitTx(page, person.id, `Shared ${run}`, TOTAL, TOTAL);
  await page.setViewportSize({ width: 390, height: 800 });
  await openPerson(page, person.id, person.name);
  await expect(ledger(page)).toBeVisible();
  await expectBadgeClear(page, `Shared ${run}`, person.name);
});
