import type { Locator, Page } from "@playwright/test";
import { test, expect } from "../../fixtures/test-fixtures";
import {
  createAccount,
  removeAccount,
  uniqueName,
  type AccountData,
} from "../../helpers/accounts";
import { createTx, openLedger, rowButton, tag } from "../../helpers/transactions";

/**
 * A transfer or conversion the server refuses (#266). As in #259, the message
 * is the last thing in the form, so in a form taller than the dialog it was
 * added below the visible part.
 */

const REFUSAL = "The server refused this transfer.";

const SCREENS = [
  { name: "short laptop", width: 1280, height: 600 },
  { name: "phone", width: 390, height: 844 },
  { name: "small phone", width: 320, height: 568 },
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

async function pick(page: Page, d: Locator, field: string, account: AccountData) {
  await d.getByRole("combobox", { name: field }).click();
  await page.getByRole("option", { name: account.name }).click();
}

/** Save twice, going back to the first field in between: the whole message shows each time. */
async function expectShownOnEveryRefusal(
  d: Locator,
  save: Locator,
  first: Locator,
  seen: { count: number },
) {
  const alert = d.getByRole("alert");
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
}

for (const { name, width, height } of SCREENS) {
  test.describe(`refused on a ${name} (#266)`, () => {
    let from: AccountData;
    let to: AccountData;

    test.beforeEach(async ({ authenticatedPage: page }) => {
      from = await createAccount(page, uniqueName("Refused from"));
      to = await createAccount(page, uniqueName("Refused to"));
      await page.setViewportSize({ width, height });
    });

    test.afterEach(async ({ authenticatedPage: page }) => {
      await removeAccount(page, from.id);
      await removeAccount(page, to.id);
    });

    test("a transfer shows why", async ({ authenticatedPage: page }) => {
      const seen = await refuse(page, /\/transfers$/);
      await openLedger(page);
      await page.getByRole("button", { name: "Transfer", exact: true }).click();
      const d = page.getByRole("dialog", { name: "Transfer" });
      await pick(page, d, "From", from);
      await pick(page, d, "To", to);
      await d.getByLabel("Amount", { exact: false }).first().fill("5");

      await expectShownOnEveryRefusal(
        d,
        d.getByRole("button", { name: "Create transfer" }),
        d.getByRole("combobox", { name: "From" }),
        seen,
      );
    });

    test("a conversion shows why", async ({ authenticatedPage: page }) => {
      const seen = await refuse(page, /\/convert-to-transfer$/);
      const title = tag("Refused ");
      await createTx(page, title, -12, { account_id: from.id });
      await openLedger(page, `q=${encodeURIComponent(title)}`);
      await rowButton(page, title).click();
      await page.getByRole("button", { name: /convert/i }).click();
      const d = page.getByRole("dialog", { name: "Convert to transfer" });
      await pick(page, d, "To account", to);

      await expectShownOnEveryRefusal(
        d,
        d.getByRole("button", { name: "Convert", exact: true }),
        d.getByRole("combobox", { name: "To account" }),
        seen,
      );
    });
  });
}
