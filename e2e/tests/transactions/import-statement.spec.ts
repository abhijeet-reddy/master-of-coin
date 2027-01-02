import { test, expect } from "../../fixtures/test-fixtures";
import { createAccount, removeAccount, uniqueName } from "../../helpers/accounts";
import { collectConsoleErrors, expectNoConsoleErrors } from "../../helpers/assertions";

/**
 * Importing a statement from a PDF (#444, #446), up to the review. Nothing is imported.
 * The files are made up: the SBI Card, Yes Bank and ICICI account samples of the backend's tests
 * (backend/tests/integration/api/test_statements/samples.rs).
 */
const file = (name: string) => `./fixtures/statements/${name}.pdf`;
const PASSWORD = "open sesame";

for (const [size, width, height] of [
  ["phone", 390, 844],
  ["desktop", 1280, 860],
] as const) {
  test(`a PDF statement is recognised, unlocked and checked on a ${size}`, async ({
    authenticatedPage: page,
  }) => {
    const errors = collectConsoleErrors(page);
    await page.setViewportSize({ width, height });
    const account = await createAccount(page, uniqueName("Rupee card"), {
      type: "CREDIT_CARD",
      currency: "INR",
    });
    try {
      await page.goto("/transactions");
      await page.waitForLoadState("networkidle");
      await page.getByRole("button", { name: "Import", exact: true }).first().click();
      const dialog = page.getByRole("dialog", { name: "Import transactions" });
      const choose = (name: string) =>
        dialog.getByLabel("PDF or CSV file").setInputFiles(file(name));
      const review = dialog.getByRole("button", { name: "Review rows" });
      await expect(dialog.getByText(/American Express India, .* and Yes Bank/)).toBeVisible();
      await dialog.getByRole("combobox", { name: "Account" }).click();
      await page.getByRole("option", { name: account.name }).click();

      await choose("bill");
      await expect(dialog.getByText("MOC doesn’t recognise this PDF")).toBeVisible();
      await expect(review).toBeDisabled();
      await dialog.getByRole("button", { name: "Choose another file" }).click();

      await choose("locked");
      await dialog.getByLabel("Password").fill("nope");
      await dialog.getByRole("button", { name: "Unlock" }).click();
      await expect(dialog.getByText(/didn’t open the file/)).toBeVisible();
      await dialog.getByLabel("Password").fill(PASSWORD);
      await page.keyboard.press("Enter");
      await expect(dialog.getByText("Yes Bank", { exact: true })).toBeVisible();
      await dialog.getByRole("button", { name: "Remove file" }).click();

      await choose("statement");
      await expect(dialog.getByText("SBI Card", { exact: true })).toBeVisible();
      await expect(dialog.getByText("Credit card, 11 Nov to 10 Dec 2026. 5 rows")).toBeVisible();
      await dialog.getByRole("button", { name: "Change, now SBI Card" }).click();
      await dialog.getByRole("combobox", { name: /Read this file as/ }).click();
      await page.getByRole("option", { name: "HDFC Bank", exact: true }).click();
      await expect(dialog.getByText(/No HDFC Bank rows in this file/)).toBeVisible();
      await expect(review).toBeDisabled();
      await dialog.getByRole("button", { name: "Use SBI Card" }).click();
      await review.click();
      await expect(dialog.getByText(/The rows add up to the statement’s closing/)).toBeVisible();
      await expect(dialog.getByLabel("Date, row 1")).toHaveValue("2026-11-18");

      // The check follows an edit, and only warns.
      await dialog.getByLabel("Amount, row 2").fill("-1400.00");
      const balance = dialog.getByRole("region", { name: "Balance check" });
      await expect(balance.getByText(/₹99\.00 off the statement’s closing/)).toBeVisible();
      await expect(balance.getByText("₹99.00 missing")).toBeVisible();
      await expect(dialog.getByRole("button", { name: "Import 5 rows" })).toBeEnabled();
      // Nothing in the table sticks out of the dialog.
      expect(await balance.evaluate((el) => el.scrollWidth - el.clientWidth)).toBe(0);
    } finally {
      await removeAccount(page, account.id);
    }
    expectNoConsoleErrors(errors);
  });
}

for (const [size, width, height] of [
  ["phone", 390, 844],
  ["desktop", 1280, 860],
] as const) {
  test(`one of several accounts in a PDF is picked and checked on a ${size}`, async ({
    authenticatedPage: page,
  }) => {
    const errors = collectConsoleErrors(page);
    await page.setViewportSize({ width, height });
    const account = await createAccount(page, uniqueName("Rupee savings"), { currency: "INR" });
    try {
      await page.goto("/transactions");
      await page.waitForLoadState("networkidle");
      await page.getByRole("button", { name: "Import", exact: true }).first().click();
      const dialog = page.getByRole("dialog", { name: "Import transactions" });
      const review = dialog.getByRole("button", { name: "Review rows" });
      await expect(dialog.getByText(/Bank account statements from Axis Bank/)).toBeVisible();
      await dialog.getByRole("combobox", { name: "Account" }).click();
      await page.getByRole("option", { name: account.name }).click();

      await dialog.getByLabel("PDF or CSV file").setInputFiles(file("accounts"));
      await expect(dialog.getByText("ICICI Bank account", { exact: true })).toBeVisible();
      await expect(dialog.getByText("2 accounts in this file. Pick one to import.")).toBeVisible();
      await expect(review).toBeDisabled();
      const which = dialog.getByRole("combobox", { name: "Account in the file" });
      await which.click();
      await page.getByRole("option", { name: "Ending in 5678" }).click();
      await expect(
        dialog.getByText("Ending in 5678, 1 Dec to 31 Dec 2026. 1 row"),
      ).toBeVisible();
      await which.click();
      await page.getByRole("option", { name: "Ending in 1234" }).click();
      await review.click();
      await expect(dialog.getByText(/Every row matches the balance printed after/)).toBeVisible();
      await expect(dialog.getByLabel("Amount, row 2")).toHaveValue("30000.00");
      await expect(dialog.getByLabel("Title, row 4")).toHaveCount(0);

      await dialog.getByLabel("Amount, row 1").fill("150.00");
      const balance = dialog.getByRole("region", { name: "Balance check" });
      await expect(balance.getByText(/Row 1, UPI\/BLUE KETTLE CAFE/)).toBeVisible();
      expect(await balance.evaluate((el) => el.scrollWidth - el.clientWidth)).toBe(0);
    } finally {
      await removeAccount(page, account.id);
    }
    expectNoConsoleErrors(errors);
  });
}
