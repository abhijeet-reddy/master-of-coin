import { test, expect } from "../../fixtures/test-fixtures";
import type { Page } from "@playwright/test";
import {
  collectConsoleErrors,
  expectNoConsoleErrors,
} from "../../helpers/assertions";
import {
  createAccount,
  removeAccount,
  uniqueName,
} from "../../helpers/accounts";
import {
  createTransfer,
  createTx,
  openLedger,
  tag,
} from "../../helpers/transactions";

/**
 * Duplicate a transaction (UI v2): from the row menu and from the detail
 * page. The copy opens in create mode, pre-filled, dated now. Transfers
 * cannot be duplicated.
 */

/** Earlier this month, so a copy dated today is distinguishable from its source. */
const yesterday = () => {
  const d = new Date();
  if (d.getDate() > 1) d.setDate(d.getDate() - 1);
  else d.setHours(0, 5);
  return d.toISOString();
};

async function openRowMenu(page: Page, title: string) {
  // A transfer has two legs with the same title; either menu will do.
  await page
    .getByRole("button", { name: `More actions for ${title}` })
    .first()
    .click();
  return page.getByRole("menu");
}

async function expectPrefilledCopy(page: Page, title: string, amount: string) {
  const dialog = page.getByRole("dialog", { name: "Duplicate transaction" });
  await expect(dialog).toBeVisible();
  await expect(dialog.getByLabel("Title")).toHaveValue(title);
  // The copy may show 4.5 or 4.50; the number is what matters.
  await expect(dialog.getByLabel("Amount")).toHaveValue(
    new RegExp(`^${amount.replace(".", "\\.")}0*$`),
  );
  // The date is today, not the source's date.
  const d = new Date();
  await expect(dialog.getByLabel("Date")).toContainText(String(d.getFullYear()));
  await expect(dialog.getByLabel("Date")).toContainText(
    String(d.getDate()).padStart(2, "0"),
  );
  await expect(dialog.getByRole("button", { name: "Add copy" })).toBeVisible();
  return dialog;
}

test.describe("Duplicate transaction", () => {
  test("row menu opens a pre-filled copy in create mode", async ({
    authenticatedPage: page,
  }) => {
    const errors = collectConsoleErrors(page);
    const title = tag("E2E dup ");
    await createTx(page, title, -18.25, { date: yesterday() });
    await openLedger(page, `q=${encodeURIComponent(title)}`);

    const menu = await openRowMenu(page, title);
    await menu.getByRole("menuitem", { name: "Duplicate" }).click();
    await expectPrefilledCopy(page, title, "18.25");
    expectNoConsoleErrors(errors);
  });

  test("saving the copy adds a second row", async ({
    authenticatedPage: page,
  }) => {
    const title = tag("E2E dup save ");
    await createTx(page, title, -4.5, { date: yesterday() });
    await openLedger(page, `q=${encodeURIComponent(title)}`);

    await (await openRowMenu(page, title))
      .getByRole("menuitem", { name: "Duplicate" })
      .click();
    const dialog = await expectPrefilledCopy(page, title, "4.5");
    await dialog.getByRole("button", { name: "Add copy" }).click();
    await expect(dialog).toBeHidden();

    await openLedger(page, `q=${encodeURIComponent(title)}`);
    await expect(
      page.getByRole("button", { name: title, exact: true }),
    ).toHaveCount(2);
  });

  test("a copy from an archived account asks for an account first (#254)", async ({
    authenticatedPage: page,
  }) => {
    const title = tag("E2E dup archived ");
    const name = uniqueName("E2E dup old");
    // The first call reads the token from the app, so load it before the API is used.
    await openLedger(page);
    const old = await createAccount(page, name, { type: "CHECKING" });
    const tx = await createTx(page, title, -20, { account_id: old.id });
    // It has a transaction, so this archives it.
    await removeAccount(page, old.id);

    await page.goto(`/transactions/${tx.id}`);
    await page.getByRole("button", { name: "Duplicate" }).click();
    const dialog = await expectPrefilledCopy(page, title, "20");
    const account = dialog.getByRole("combobox", { name: /^Account/ });
    await expect(account).toHaveText("Pick an account");
    await dialog.getByRole("button", { name: "Add copy" }).click();
    await expect(
      dialog.getByText("Pick the account it was paid from"),
    ).toBeVisible();

    await account.click();
    const option = page.getByRole("option").first();
    await expect(page.getByRole("option", { name })).toHaveCount(0);
    await option.click();
    await dialog.getByRole("button", { name: "Add copy" }).click();
    await expect(dialog).toBeHidden();

    // The archived account still has only the original.
    await openLedger(page, `account=${old.id}`);
    await expect(
      page.getByRole("button", { name: title, exact: true }),
    ).toHaveCount(1);
  });

  test("cancel closes the copy without creating anything", async ({
    authenticatedPage: page,
  }) => {
    const title = tag("E2E dup cancel ");
    await createTx(page, title, -2);
    await openLedger(page, `q=${encodeURIComponent(title)}`);
    await (await openRowMenu(page, title))
      .getByRole("menuitem", { name: "Duplicate" })
      .click();
    const dialog = page.getByRole("dialog", { name: "Duplicate transaction" });
    await dialog.getByRole("button", { name: "Cancel" }).click();
    await expect(dialog).toBeHidden();
    await openLedger(page, `q=${encodeURIComponent(title)}`);
    await expect(
      page.getByRole("button", { name: title, exact: true }),
    ).toHaveCount(1);
  });

  test("transfers cannot be duplicated", async ({ authenticatedPage: page }) => {
    const title = tag("E2E dup xfer ");
    const made = await createTransfer(page, title, 7);
    test.skip(!made, "needs two accounts in the same currency");
    await openLedger(page, `q=${encodeURIComponent(title)}`);
    const menu = await openRowMenu(page, title);
    await expect(menu.getByRole("menuitem", { name: "Duplicate" })).toBeDisabled();
  });

  test("detail page Duplicate opens a pre-filled copy", async ({
    authenticatedPage: page,
  }) => {
    const title = tag("E2E dup page ");
    const tx = await createTx(page, title, -9.99, { date: yesterday() });
    await page.goto(`/transactions/${tx.id}`);
    await expect(page.getByRole("article", { name: title })).toBeVisible();
    await page.getByRole("button", { name: "Duplicate" }).click();
    await expectPrefilledCopy(page, title, "9.99");
  });
});
