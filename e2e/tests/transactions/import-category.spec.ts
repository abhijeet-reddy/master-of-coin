import type { Locator, Page } from "@playwright/test";
import { test, expect } from "../../fixtures/test-fixtures";
import {
  collectConsoleErrors,
  expectNoConsoleErrors,
} from "../../helpers/assertions";
import { api } from "../../helpers/api";
import { createCategory, removeCategory } from "../../helpers/categories";
import { spendingAccounts, tag } from "../../helpers/transactions";

/** Picking categories in the import review (#182), through a real CSV import. */

interface ImportedTx {
  id: string;
  title: string;
  category_id: string | null;
}

/** Upload one CSV with these titles and stop at the review step. */
async function openReview(page: Page, titles: string[]) {
  const [account] = await spendingAccounts(page);
  const time = new Date(Date.now() - 86_400_000).toISOString().slice(0, 19).replace("T", " ");
  // Amounts no other row is likely to have, so nothing is flagged as a duplicate.
  const base = 1000 + Math.floor(Math.random() * 8000);
  const csv = [
    "id,time,merchant,type,amount,card",
    ...titles.map((t, i) => `${i},${time},${t},Purchase,€-${base + i}.37,1234`),
  ].join("\n");

  await page.goto("/transactions");
  await page.waitForLoadState("networkidle");
  await page.getByRole("button", { name: "Import", exact: true }).first().click();
  const dialog = page.getByRole("dialog", { name: "Import transactions" });
  await dialog.getByRole("combobox", { name: "Account" }).click();
  await page.getByRole("option", { name: account.name }).first().click();
  await dialog
    .getByLabel("CSV file")
    .setInputFiles({ name: "statement.csv", mimeType: "text/csv", buffer: Buffer.from(csv) });
  await dialog.getByRole("button", { name: "Review rows" }).click();
  await expect(dialog.getByLabel(`Title, row ${titles.length}`)).toBeVisible();
  return dialog;
}

const rowCategory = (dialog: Locator, n: number) =>
  dialog.getByRole("combobox", { name: `Category, row ${n}`, exact: true });

/** Open a category picker, narrow it by typing, and pick the match. */
async function pick(page: Page, picker: Locator, name: string) {
  await picker.click();
  await page.getByPlaceholder("Search categories").fill(name);
  await page.getByRole("option", { name }).click();
  await expect(page.getByPlaceholder("Search categories")).toBeHidden();
}

for (const [size, viewport] of [
  ["desktop", { width: 1280, height: 800 }],
  ["phone", { width: 390, height: 844 }],
] as const) {
  test(`categories picked in the review are on the imported rows (${size})`, async ({
    authenticatedPage: page,
  }) => {
    await page.setViewportSize(viewport);
    const errors = collectConsoleErrors(page);
    const run = tag("Imp ");
    const food = await createCategory(page, `${run} food`);
    const fun = await createCategory(page, `${run} fun`);
    const titles = [1, 2, 3, 4].map((n) => `${run} row ${n}`);
    let imported: ImportedTx[] = [];

    try {
      const dialog = await openReview(page, titles);
      await expect(rowCategory(dialog, 1)).toContainText("Uncategorised");
      const box = await rowCategory(dialog, 1).boundingBox();
      expect(box!.x + box!.width).toBeLessThanOrEqual(viewport.width);

      await pick(page, rowCategory(dialog, 3), fun.name);

      // Rows 1 and 2 only: 3 keeps its own category and 4 stays empty.
      await dialog.getByRole("checkbox", { name: "Import row 3" }).click();
      await dialog.getByRole("checkbox", { name: "Import row 4" }).click();
      await pick(
        page,
        dialog.getByRole("combobox", { name: "Set category for selected rows" }),
        food.name,
      );
      await expect(dialog.getByRole("status")).toHaveText(`${food.name} set on 2 rows.`);
      await expect(rowCategory(dialog, 1)).toContainText(food.name);
      await expect(rowCategory(dialog, 2)).toContainText(food.name);
      await expect(rowCategory(dialog, 3)).toContainText(fun.name);
      await expect(rowCategory(dialog, 4)).toContainText("Uncategorised");

      await dialog.getByRole("checkbox", { name: "Select all rows" }).click();
      const response = page.waitForResponse((r) => r.url().endsWith("/transactions/bulk-create"));
      await dialog.getByRole("button", { name: "Import 4 rows" }).click();
      expect((await response).ok()).toBeTruthy();
      await expect(dialog.getByText("4 transactions imported")).toBeVisible();

      const list = await api<ImportedTx[]>(
        page,
        "GET",
        `/transactions?search=${encodeURIComponent(run)}&limit=50`,
      );
      imported = list.filter((t) => titles.includes(t.title));
      expect(
        Object.fromEntries(imported.map((t) => [t.title, t.category_id ?? null])),
      ).toEqual({
        [titles[0]]: food.id,
        [titles[1]]: food.id,
        [titles[2]]: fun.id,
        [titles[3]]: null,
      });
      expectNoConsoleErrors(errors);
    } finally {
      for (const t of imported) await api(page, "DELETE", `/transactions/${t.id}`);
      await removeCategory(page, food.id);
      await removeCategory(page, fun.id);
    }
  });
}
