import type { Locator } from "@playwright/test";
import { test, expect } from "../../fixtures/test-fixtures";
import {
  collectConsoleErrors,
  expectNoConsoleErrors,
} from "../../helpers/assertions";
import { api } from "../../helpers/api";
import { createCategory, removeCategory } from "../../helpers/categories";
import { openReview } from "../../helpers/import";
import {
  createTransfer,
  createTx,
  ledger,
  openLedger,
  rowButton,
  tag,
} from "../../helpers/transactions";

/** Transactions without a category carry a warning icon (#369). */

const warning = (scope: Locator) => scope.locator("svg.lucide-triangle-alert");

for (const [size, viewport] of [
  ["desktop", { width: 1280, height: 800 }],
  ["phone", { width: 390, height: 844 }],
] as const) {
  test(`the mark goes as soon as a category is set (${size})`, async ({
    authenticatedPage: page,
  }) => {
    await page.setViewportSize(viewport);
    const errors = collectConsoleErrors(page);
    const run = tag("Mark ");
    // No emoji of its own, so its tile is the plain tag icon.
    const plain = await createCategory(page, `${run} plain`, { icon: null });
    const tx = await createTx(page, `${run} coffee`, -4.2);
    try {
      await openLedger(page, `q=${encodeURIComponent(run)}`);
      await expect(rowButton(page, tx.title)).toBeVisible();
      await expect(ledger(page).getByText("Uncategorised", { exact: true })).toBeVisible();
      await expect(warning(ledger(page))).toHaveCount(1);

      await rowButton(page, tx.title).click();
      const detail = page.getByRole("article", { name: tx.title });
      await expect(detail.getByText("Uncategorised", { exact: true })).toBeVisible();
      await expect(warning(detail)).toHaveCount(2);

      await page.getByRole("button", { name: "Edit", exact: true }).click();
      const form = page.getByRole("dialog", { name: "Edit transaction" });
      await form.getByRole("combobox", { name: /^Category/ }).click();
      await page.getByPlaceholder("Search categories").fill(plain.name);
      await page.getByRole("option", { name: plain.name }).click();
      await form.getByRole("button", { name: "Save changes" }).click();
      await expect(form).toBeHidden();

      // No reload: the open detail and the row behind it both change.
      await expect(page.locator("svg.lucide-triangle-alert")).toHaveCount(0);
      await expect(page.getByText(plain.name, { exact: true }).first()).toBeVisible();
      await expect(ledger(page).locator("svg.lucide-tag")).toHaveCount(1);
      expectNoConsoleErrors(errors);
    } finally {
      await api(page, "DELETE", `/transactions/${tx.id}`);
      await removeCategory(page, plain.id);
    }
  });
}

test("a transfer is not marked", async ({ authenticatedPage: page }) => {
  const title = tag("Mark move ");
  const transfer = await createTransfer(page, title, 12);
  test.skip(!transfer, "needs two accounts in one currency");
  try {
    await openLedger(page, `q=${encodeURIComponent(title)}`);
    await expect(rowButton(page, title).first()).toBeVisible();
    await expect(warning(ledger(page))).toHaveCount(0);
    await expect(ledger(page).getByText("Uncategorised")).toHaveCount(0);
  } finally {
    await api(page, "DELETE", `/transactions/${transfer!.from_transaction.id}`);
  }
});

test("the import review marks only rows that will need a category", async ({
  authenticatedPage: page,
}) => {
  const run = tag("Mark imp ");
  const { dialog } = await openReview(page, [`${run} one`, `${run} two`]);
  const picker = (n: number) =>
    dialog.getByRole("combobox", { name: `Category, row ${n}`, exact: true });
  await expect(warning(picker(1))).toHaveCount(1);
  await expect(warning(picker(2))).toHaveCount(1);

  await dialog.getByRole("checkbox", { name: "Import row 2" }).click();
  await expect(warning(picker(2))).toHaveCount(0);
  await expect(warning(picker(1))).toHaveCount(1);
});
