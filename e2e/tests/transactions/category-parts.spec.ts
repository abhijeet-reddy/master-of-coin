import { test, expect } from "../../fixtures/test-fixtures";
import {
  collectConsoleErrors,
  expectNoConsoleErrors,
} from "../../helpers/assertions";
import { createCategory, removeCategory } from "../../helpers/categories";
import { openLedger, tag } from "../../helpers/transactions";

/**
 * Dividing one transaction between categories (#348): create, edit and remove the parts,
 * and a category's page counts only its own part.
 */
for (const [name, width] of [
  ["desktop", 1280],
  ["phone", 390],
] as const) {
  test(`a transaction is divided between categories on ${name}`, async ({
    authenticatedPage: page,
  }) => {
    const errors = collectConsoleErrors(page);
    await page.setViewportSize({ width, height: 860 });
    await openLedger(page);
    const food = await createCategory(page, tag("E2E food "));
    const care = await createCategory(page, tag("E2E care "));
    await page.reload();
    const title = tag("E2E parts ");

    await page
      .getByRole("button", { name: "Add transaction", exact: true })
      .first()
      .click();
    const add = page.getByRole("dialog", { name: "Add transaction" });
    await add.getByLabel("Account").click();
    await page.getByRole("option").first().click();
    await add.getByLabel("Title").fill(title);
    await add.getByLabel("Amount").fill("50");
    await add.getByRole("switch", { name: "Divide between categories" }).click();
    const group = add.getByRole("group", { name: "Categories" });
    const pick = async (n: number, category: string) => {
      await group.getByRole("combobox", { name: `Category ${n}` }).click();
      await page.getByRole("option", { name: category }).click();
    };
    await pick(1, food.name);
    await pick(2, care.name);
    await group.getByLabel("Amount").nth(0).fill("35");
    await group.getByLabel("Amount").nth(1).fill("10");

    // A total that doesn't add up is refused, and nothing closes.
    await add.getByRole("button", { name: "Add transaction" }).click();
    await expect(group.getByRole("alert")).toContainText(
      "The parts add up to 45.00, but the amount is 50.00",
    );
    await group
      .getByRole("button", { name: "Put the rest in the last part" })
      .click();
    await expect(group.getByLabel("Amount").nth(1)).toHaveValue("15.00");
    await expect(group.getByRole("alert")).toHaveCount(0);
    // Nothing in the form is wider than the dialog.
    expect(
      await group.evaluate((el) => el.scrollWidth - el.clientWidth),
    ).toBeLessThanOrEqual(0);
    await add.getByRole("button", { name: "Add transaction" }).click();
    await expect(add).toBeHidden();

    // The category's page finds it and counts its part.
    await page.goto(`/categories/${care.id}`);
    await expect(page.getByText(title).first()).toBeVisible();
    await expect(page.getByText(/Counts\s*€15\.00/i).first()).toBeVisible();

    await openLedger(page);
    await page.getByRole("button", { name: title, exact: true }).click();
    const detail = page.getByRole("article", { name: title });
    const parts = detail.getByRole("region", { name: "Categories" });
    await expect(parts).toContainText(food.name);
    await expect(parts).toContainText("35.00");

    // Back to one category.
    await page.getByRole("button", { name: "Edit", exact: true }).click();
    const edit = page.getByRole("dialog", { name: "Edit transaction" });
    await edit
      .getByRole("switch", { name: "Divide between categories" })
      .click();
    await edit.getByRole("button", { name: "Save changes" }).click();
    await expect(edit).toBeHidden();
    await expect(parts).toHaveCount(0);
    await expect(detail.getByText(food.name).first()).toBeVisible();

    await removeCategory(page, food.id);
    await removeCategory(page, care.id);
    expectNoConsoleErrors(errors);
  });
}
