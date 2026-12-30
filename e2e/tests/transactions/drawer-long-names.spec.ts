import type { Locator, Page } from "@playwright/test";
import { test, expect } from "../../fixtures/test-fixtures";
import {
  collectConsoleErrors,
  expectNoConsoleErrors,
} from "../../helpers/assertions";
import { createSplitTx } from "../../helpers/people";
import {
  createPerson,
  openLedger,
  rowButton,
  tag,
} from "../../helpers/transactions";

/**
 * The transaction's detail, in the drawer and on its own page (#283). A split badge
 * never wrapped, so a long name made the content wider than the drawer and cut off the
 * values on the right. In the Split list the name ran under the person's share.
 */

const LONG = "Wolfeschlegelsteinhausenbergerdorff";

/** Nothing scrolls sideways, every value is inside the detail, and no name meets its value. */
async function expectDetailFits(detail: Locator, person: string) {
  const badge = detail.locator("span").filter({ hasText: /^Split / }).first();
  await expect(badge).toContainText(person);
  await expect(detail.getByText(`${person} owes you`)).toBeVisible();

  // Polled: the blocks rise into place.
  await expect(async () => {
    const r = await detail.evaluate((el) => {
      const panel = el.parentElement!;
      const pad = parseFloat(getComputedStyle(panel).paddingRight);
      const edge = panel.getBoundingClientRect().left + panel.clientWidth - pad;
      const textRight = (node: Element) => {
        const range = document.createRange();
        range.selectNodeContents(node);
        return range.getBoundingClientRect().right;
      };
      return {
        sideways: panel.scrollWidth - panel.clientWidth,
        cut: [...el.querySelectorAll("dt, dd, data")]
          .filter((n) => textRight(n) > edge + 1)
          .map((n) => n.textContent),
        overlaps: [...el.querySelectorAll("dt")]
          .filter((dt) => {
            const value = dt.nextElementSibling!.firstElementChild;
            return value && textRight(dt) > value.getBoundingClientRect().left;
          })
          .map((dt) => dt.textContent),
      };
    });
    expect(r).toEqual({ sideways: 0, cut: [], overlaps: [] });

    const [d, b] = [(await detail.boundingBox())!, (await badge.boundingBox())!];
    expect(b.x + b.width).toBeLessThanOrEqual(d.x + d.width + 1);
    expect(
      await badge.evaluate((el) => el.scrollWidth - el.clientWidth),
    ).toBeLessThanOrEqual(0);
  }).toPass({ timeout: 5000 });
}

async function seed(page: Page, total: number) {
  const run = tag("");
  const person = await createPerson(page, `${LONG} ${run}`);
  const tx = await createSplitTx(page, person.id, `Long ${run}`, total, total);
  return { run, person, tx };
}

for (const width of [320, 390, 1280]) {
  for (const total of [45, 1034557.88]) {
    test(`the drawer shows every value of a ${total} split at ${width}px (#283)`, async ({
      authenticatedPage: page,
    }) => {
      const errors = collectConsoleErrors(page);
      const { run, person, tx } = await seed(page, total);
      await page.setViewportSize({ width, height: 800 });
      await openLedger(page, `q=${run}`);
      await rowButton(page, tx.title).click();
      const detail = page.getByRole("dialog").getByRole("article", { name: tx.title });
      await expectDetailFits(detail, person.name);
      expectNoConsoleErrors(errors);
    });
  }
}

test("the transaction's own page shows every value on a phone (#283)", async ({
  authenticatedPage: page,
}) => {
  const { person, tx } = await seed(page, 1034557.88);
  await page.setViewportSize({ width: 320, height: 800 });
  await page.goto(`/transactions/${tx.id}`);
  await expectDetailFits(page.getByRole("article", { name: tx.title }), person.name);
});
