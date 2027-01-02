import { test, expect } from "../../fixtures/test-fixtures";
import {
  createAccount,
  removeAccount,
  uniqueName,
} from "../../helpers/accounts";
import {
  collectConsoleErrors,
  expectNoConsoleErrors,
} from "../../helpers/assertions";

/**
 * Importing a bank's own CSV (#445), up to the review. Nothing is imported. The file is made up,
 * and a column name of its own per run keeps the remembered columns of one run out of the next.
 */
const statement = (own: string) =>
  [
    "Account statement,,,,",
    `Txn Date,Narration,${own},Withdrawal,Deposit`,
    '03/11/2026,Rent to landlord,41,"32,000.00",',
    '05/11/2026,Salary,42,,"1,25,000.00"',
    ',Total,,"32,000.00","1,25,000.00"',
  ].join("\n");

for (const [size, width, height] of [
  ["phone", 390, 844],
  ["desktop", 1280, 860],
] as const) {
  test(`the columns of a CSV are matched once on a ${size}`, async ({
    authenticatedPage: page,
  }) => {
    const errors = collectConsoleErrors(page);
    await page.setViewportSize({ width, height });
    const account = await createAccount(page, uniqueName("Rupee savings"), {
      type: "SAVINGS",
      currency: "INR",
    });
    const csv = statement(uniqueName("Ref"));
    try {
      await page.goto("/transactions");
      await page.waitForLoadState("networkidle");
      await page
        .getByRole("button", { name: "Import", exact: true })
        .first()
        .click();
      const dialog = page.getByRole("dialog", { name: "Import transactions" });
      const choose = () =>
        dialog.getByLabel("PDF or CSV file").setInputFiles({
          name: "november.csv",
          mimeType: "text/csv",
          buffer: Buffer.from(csv),
        });
      const review = dialog.getByRole("button", { name: "Review rows" });
      await dialog.getByRole("combobox", { name: "Account" }).click();
      await page.getByRole("option", { name: account.name }).click();

      await choose();
      await expect(dialog.getByText("New columns")).toBeVisible();
      await dialog.getByRole("button", { name: "Match columns" }).click();
      const moc = dialog.getByRole("region", { name: "In MOC" });
      await expect(moc.getByText("Which day?").first()).toBeVisible();
      await expect(review).toBeDisabled();
      await dialog.getByLabel("3 November").check({ force: true });
      await expect(moc.getByText("3 Nov 2026")).toBeVisible();
      await expect(moc.getByText("-₹32,000.00")).toBeVisible();
      await expect(moc.getByText("+₹125,000.00")).toBeVisible();
      await expect(moc.getByText("Line 5 has no date.")).toBeVisible();
      // Only the file's own table scrolls sideways, once the rows have settled.
      await expect
        .poll(() => moc.evaluate((el) => el.scrollWidth - el.clientWidth))
        .toBe(0);
      await review.click();
      await expect(dialog.getByLabel("Date, row 1")).toHaveValue("2026-11-03");
      await expect(dialog.getByLabel("Amount, row 2")).toHaveValue("125000.00");

      await dialog.getByRole("button", { name: "Back" }).click();
      await dialog.getByRole("button", { name: "Back" }).click();
      await dialog.getByRole("button", { name: "Remove file" }).click();
      await choose();
      await expect(dialog.getByText("Columns as last time")).toBeVisible();
      await review.click();
      await expect(dialog.getByLabel("Date, row 1")).toHaveValue("2026-11-03");
    } finally {
      await removeAccount(page, account.id);
    }
    expectNoConsoleErrors(errors);
  });
}

test("a CSV that never shows money in asks about it on a phone", async ({
  authenticatedPage: page,
}) => {
  const errors = collectConsoleErrors(page);
  await page.setViewportSize({ width: 390, height: 844 });
  const account = await createAccount(page, uniqueName("Rupee card"), {
    type: "SAVINGS",
    currency: "INR",
  });
  try {
    await page.goto("/transactions");
    await page.waitForLoadState("networkidle");
    await page
      .getByRole("button", { name: "Import", exact: true })
      .first()
      .click();
    const dialog = page.getByRole("dialog", { name: "Import transactions" });
    await dialog.getByRole("combobox", { name: "Account" }).click();
    await page.getByRole("option", { name: account.name }).click();
    await dialog.getByLabel("PDF or CSV file").setInputFiles({
      name: "card.csv",
      mimeType: "text/csv",
      buffer: Buffer.from(
        [
          `Date,Description,${uniqueName("Ref")},Amount`,
          '2026-11-03,Corner Books,a,"1,299.00"',
          '2026-11-05,PAYMENT RECEIVED. THANK YOU,b,"5,000.00"',
        ].join("\n"),
      ),
    });
    await dialog.getByRole("button", { name: "Match columns" }).click();
    const notice = dialog.getByText(
      "This file doesn’t say which rows are money in",
    );
    await expect(notice).toBeVisible();
    await dialog.getByRole("button", { name: "Review rows" }).click();
    const amount = dialog.getByLabel("Amount, row 2");
    await expect(amount).toHaveValue("-5000.00");
    const way = dialog.getByRole("region", { name: "Money in or out" });
    await expect(way).toBeVisible();
    await way.getByRole("checkbox", { name: /PAYMENT RECEIVED/ }).click();
    await expect(amount).toHaveValue("5000.00");
    await expect(way.getByText("+₹5,000.00")).toBeVisible();
    await expect
      .poll(() => way.evaluate((el) => el.scrollWidth - el.clientWidth))
      .toBe(0);
    await way.getByRole("checkbox", { name: /PAYMENT RECEIVED/ }).click();
    await expect(amount).toHaveValue("-5000.00");
  } finally {
    await removeAccount(page, account.id);
  }
  expectNoConsoleErrors(errors);
});
