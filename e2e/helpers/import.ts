import { expect, type Page } from "@playwright/test";
import { spendingAccounts } from "./transactions";

/**
 * Upload one CSV of payments with these titles and stop at the review step,
 * on an account other than `notAccountId`.
 * `amounts` are the absolute amounts, unlikely to be on any other row, so
 * nothing is flagged as a duplicate.
 */
export async function openReview(page: Page, titles: string[], notAccountId?: string) {
  const [account] = (await spendingAccounts(page)).filter((a) => a.id !== notAccountId);
  const date = new Date(Date.now() - 86_400_000);
  const time = date.toISOString().slice(0, 19).replace("T", " ");
  const base = 1000 + Math.floor(Math.random() * 8000);
  const amounts = titles.map((_, i) => `${base + i}.37`);
  const csv = [
    "id,time,merchant,type,amount,card",
    ...titles.map((t, i) => `${i},${time},${t},Purchase,€-${amounts[i]},1234`),
  ].join("\n");

  await page.goto("/transactions");
  await page.waitForLoadState("networkidle");
  await page.getByRole("button", { name: "Import", exact: true }).first().click();
  const dialog = page.getByRole("dialog", { name: "Import transactions" });
  await dialog.getByRole("combobox", { name: "Account" }).click();
  await page.getByRole("option", { name: account.name }).first().click();
  await dialog
    .getByLabel("PDF or CSV file")
    .setInputFiles({ name: "statement.csv", mimeType: "text/csv", buffer: Buffer.from(csv) });
  await dialog.getByRole("button", { name: "Review rows" }).click();
  await expect(dialog.getByLabel(`Title, row ${titles.length}`)).toBeVisible();
  return { dialog, account, amounts, date };
}
