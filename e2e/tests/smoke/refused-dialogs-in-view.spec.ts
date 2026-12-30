import type { Locator, Page } from "@playwright/test";
import { test, expect } from "../../fixtures/test-fixtures";
import { openAccounts } from "../../helpers/accounts";
import { openBudgets } from "../../helpers/budgets";
import { openCategories } from "../../helpers/categories";
import { openPeople } from "../../helpers/people";

/**
 * A budget, account, person or category the server refuses (#274). As in #259
 * and #266, the message is the last thing in the form, so in a form taller than
 * the dialog it was added below the visible part.
 */

const REFUSAL = "The server refused this save.";

const SCREENS = [
  { name: "short laptop", width: 1280, height: 600 },
  { name: "phone", width: 390, height: 844 },
  { name: "small phone", width: 320, height: 568 },
];

interface Flow {
  what: string;
  url: RegExp;
  open: (page: Page) => Promise<void>;
  /** The page's button, which is also the dialog's title. */
  add: string;
  save: string;
  fill?: (d: Locator) => Promise<void>;
}

const FLOWS: Flow[] = [
  {
    what: "a budget",
    url: /\/budgets$/,
    open: openBudgets,
    add: "Create budget",
    save: "Create budget",
    fill: (d) => d.getByLabel("Limit").fill("100"),
  },
  {
    what: "an account",
    url: /\/accounts$/,
    open: openAccounts,
    add: "Add account",
    save: "Create account",
  },
  {
    what: "a person",
    url: /\/people$/,
    open: openPeople,
    add: "Add person",
    save: "Add person",
  },
  {
    what: "a category",
    url: /\/categories$/,
    open: openCategories,
    add: "Create category",
    save: "Create category",
  },
];

/** Answer matching POSTs with a 422, counting them. */
async function refuse(page: Page, url: RegExp) {
  const seen = { count: 0 };
  await page.route(url, async (route) => {
    if (route.request().method() !== "POST") return route.fallback();
    seen.count += 1;
    await route.fulfill({ status: 422, json: { error: REFUSAL } });
  });
  return seen;
}

for (const { name, width, height } of SCREENS) {
  test.describe(`refused on a ${name} (#274)`, () => {
    for (const flow of FLOWS) {
      test(`${flow.what} shows why`, async ({ authenticatedPage: page }) => {
        const seen = await refuse(page, flow.url);
        await page.setViewportSize({ width, height });
        await flow.open(page);
        await page.getByRole("button", { name: flow.add }).first().click();
        const d = page.getByRole("dialog", { name: flow.add });
        const first = d.getByLabel("Name");
        await first.fill("Refused");
        await flow.fill?.(d);

        const save = d.getByRole("button", { name: flow.save });
        const alert = d.getByRole("alert");
        // Twice, going back to the first field in between: it shows each time.
        for (const attempt of [1, 2]) {
          await first.scrollIntoViewIfNeeded();
          await save.click();
          await expect.poll(() => seen.count).toBe(attempt);
          await expect(alert).toHaveText(REFUSAL);
          await expect(alert).toBeInViewport({ ratio: 1 });
          // Between the dialog's header and its footer, not under the buttons.
          const [a, s] = [await alert.boundingBox(), await save.boundingBox()];
          expect(a!.y + a!.height).toBeLessThanOrEqual(s!.y);
        }
      });
    }
  });
}
