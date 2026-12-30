import { test, expect } from "../../fixtures/test-fixtures";
import {
  collectConsoleErrors,
  expectNoConsoleErrors,
} from "../../helpers/assertions";
import { createCategory, removeCategory } from "../../helpers/categories";
import { createTx, openLedger, tag } from "../../helpers/transactions";

/**
 * Emptying Notes or removing the category in the edit form removes it (#324). The
 * dialog used to close as if it had saved, with the old values still there.
 */
test("the edit form removes notes and the category", async ({
  authenticatedPage: page,
}) => {
  const errors = collectConsoleErrors(page);
  const title = tag("E2E clear ");
  // The first call reads the token from the app, so load it before the API is used.
  await openLedger(page);
  const category = await createCategory(page, tag("E2E clear cat "));
  const tx = await createTx(page, title, -12.5, {
    notes: "Table by the window",
    category_id: category.id,
  });

  await page.goto(`/transactions/${tx.id}`);
  const detail = page.getByRole("article", { name: title });
  await expect(detail.getByText("Table by the window")).toBeVisible();

  const dialog = page.getByRole("dialog", { name: "Edit transaction" });
  const edit = page.getByRole("button", { name: "Edit", exact: true });
  const save = dialog.getByRole("button", { name: "Save changes" });

  await edit.click();
  await dialog.getByLabel("Notes").fill("");
  await save.click();
  await expect(dialog).toBeHidden();
  await expect(detail.getByText("No notes")).toBeVisible();
  // Only the notes went.
  await expect(detail.getByText(category.name).first()).toBeVisible();

  await edit.click();
  await dialog.getByRole("combobox", { name: /^Category/ }).click();
  await page.getByRole("option", { name: "None", exact: true }).click();
  await save.click();
  await expect(dialog).toBeHidden();
  await expect(detail.getByText(category.name)).toHaveCount(0);

  // Both are gone on the server, not only on screen.
  await page.reload();
  await expect(detail.getByText("No notes")).toBeVisible();
  await expect(detail.getByText(category.name)).toHaveCount(0);

  await removeCategory(page, category.id);
  expectNoConsoleErrors(errors);
});
