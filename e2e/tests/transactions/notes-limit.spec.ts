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
 * Notes longer than the server takes (#337) are refused by the form itself. Notes
 * sit at the bottom of the form, so on a phone the message was added below the
 * visible part.
 */

const MESSAGE = "Keep notes to 1000 characters or fewer";

const SCREENS = [
  { name: "short laptop", width: 1280, height: 600 },
  { name: "phone", width: 390, height: 844 },
  { name: "small phone", width: 320, height: 568 },
];

async function pick(page: Page, d: Locator, field: string, account: AccountData) {
  await d.getByRole("combobox", { name: field }).click();
  await page.getByRole("option", { name: account.name }).click();
}

/** Refused at 1001 characters with the message in view and nothing sent, saved at 1000. */
async function expectLimit(page: Page, d: Locator, save: Locator, top: Locator) {
  const writes: string[] = [];
  page.on("request", (r) => {
    if (r.method() !== "GET" && r.url().includes("/api/")) writes.push(r.url());
  });
  const notes = d.getByLabel("Notes");
  const alert = d.getByRole("alert");

  await notes.fill("n".repeat(1001));
  // Twice, going back to the top field in between: it shows each time.
  for (let attempt = 1; attempt <= 2; attempt += 1) {
    await top.scrollIntoViewIfNeeded();
    await save.click();
    await expect(notes).toBeFocused();
    await expect(alert).toHaveText(MESSAGE);
    await expect(alert).toBeInViewport({ ratio: 1 });
    // Between the dialog's header and its footer, not under the buttons.
    const [a, s] = [await alert.boundingBox(), await save.boundingBox()];
    expect(a!.y + a!.height).toBeLessThanOrEqual(s!.y);
  }
  expect(writes).toEqual([]);

  await notes.fill("n".repeat(1000));
  await save.click();
  await expect(d).toBeHidden();
  expect(writes).toHaveLength(1);
}

for (const { name, width, height } of SCREENS) {
  test.describe(`notes limit on a ${name} (#337)`, () => {
    let from: AccountData;
    let to: AccountData;

    test.beforeEach(async ({ authenticatedPage: page }) => {
      from = await createAccount(page, uniqueName("Notes from"));
      to = await createAccount(page, uniqueName("Notes to"));
      await page.setViewportSize({ width, height });
    });

    test.afterEach(async ({ authenticatedPage: page }) => {
      await removeAccount(page, from.id);
      await removeAccount(page, to.id);
    });

    test("editing a transaction", async ({ authenticatedPage: page }) => {
      const title = tag("Notes ");
      await createTx(page, title, -12, { account_id: from.id });
      await openLedger(page, `q=${encodeURIComponent(title)}`);
      await rowButton(page, title).click();
      await page.getByRole("button", { name: "Edit" }).click();
      const d = page.getByRole("dialog", { name: "Edit transaction" });
      const save = d.getByRole("button", { name: "Save changes" });
      await expectLimit(page, d, save, d.getByLabel("Title"));
    });

    test("a transfer", async ({ authenticatedPage: page }) => {
      await openLedger(page);
      await page.getByRole("button", { name: "Transfer", exact: true }).click();
      const d = page.getByRole("dialog", { name: "Transfer" });
      await pick(page, d, "From", from);
      await pick(page, d, "To", to);
      await d.getByLabel("Amount", { exact: false }).first().fill("5");
      const save = d.getByRole("button", { name: "Create transfer" });
      await expectLimit(page, d, save, d.getByRole("combobox", { name: "From" }));
    });
  });
}
