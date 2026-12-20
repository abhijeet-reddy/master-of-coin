import { test, expect } from "../../fixtures/test-fixtures";
import {
  collectConsoleErrors,
  expectNoConsoleErrors,
} from "../../helpers/assertions";
import {
  card,
  createAccount,
  openAccount,
  openAccounts,
  removeAccount,
  uniqueName,
} from "../../helpers/accounts";
import { api } from "../../helpers/api";
import { createCategory, removeCategory } from "../../helpers/categories";

/**
 * Account detail (UI v2): panels, breadcrumb, the account-scoped ledger
 * with add-transaction pre-filled (#49), the error state, and the
 * TrueLayer return landing back on the account.
 */

test.describe("Account detail", () => {
  test("opens from its card with panels, breadcrumb and the ledger", async ({
    authenticatedPage: page,
  }) => {
    const errors = collectConsoleErrors(page);
    const name = uniqueName("E2E Detail");
    const acc = await createAccount(page, name, { type: "CASH", balance: 10 });
    await openAccounts(page);

    await card(page, name).getByRole("link", { name }).click();
    await expect(page).toHaveURL(new RegExp(`/accounts/${acc.id}$`));
    await expect(page.getByRole("heading", { level: 1, name })).toBeVisible();

    const crumbs = page.getByRole("navigation", { name: "Breadcrumb" });
    await expect(crumbs.getByRole("link", { name: "Accounts" })).toHaveAttribute(
      "href",
      "/accounts",
    );
    for (const panel of ["Account", "Balance history", "Provider", "Drift"]) {
      await expect(page.getByRole("region", { name: new RegExp(panel) }).first()).toBeVisible();
    }
    // A manual cash account has nothing to sync.
    await expect(page.getByRole("button", { name: /^Sync (bank|portfolio)/ })).toHaveCount(0);
    await expect(page.getByRole("region", { name: "Ledger" })).toBeVisible();
    expectNoConsoleErrors(errors);

    await removeAccount(page, acc.id);
  });

  test("Add transaction pre-selects the account (#49)", async ({
    authenticatedPage: page,
  }) => {
    const name = uniqueName("E2E Prefill");
    const acc = await createAccount(page, name, { type: "CHECKING" });
    await openAccount(page, acc.id, name);

    await page.getByRole("button", { name: "Add transaction", exact: true }).first().click();
    const dialog = page.getByRole("dialog", { name: "Add transaction" });
    await expect(dialog).toBeVisible();
    await expect(dialog.getByLabel("Account")).toContainText(name);
    await page.keyboard.press("Escape");

    await removeAccount(page, acc.id);
  });

  test("a filter finds matches beyond the first page of the account (#78)", async ({
    authenticatedPage: page,
  }) => {
    test.setTimeout(120_000);
    await page.setViewportSize({ width: 1440, height: 900 });
    const name = uniqueName("E2E Filter");
    const acc = await createAccount(page, name, { type: "CHECKING" });
    const cat = await createCategory(page, uniqueName("E2E Needle"));
    // 105 newer rows fill page 1 (100 rows); the two category rows are the
    // oldest this month, so they only exist on page 2 of the unfiltered list.
    const monthStart = new Date();
    monthStart.setDate(1);
    monthStart.setHours(0, 1, 0, 0);
    const now = new Date().toISOString();
    for (let i = 0; i < 105; i += 15) {
      await Promise.all(
        Array.from({ length: Math.min(15, 105 - i) }, (_, j) =>
          api(page, "POST", "/transactions", {
            account_id: acc.id,
            title: `Filler ${i + j}`,
            amount: -1,
            date: now,
          }),
        ),
      );
    }
    for (const title of ["Needle one", "Needle two"]) {
      await api(page, "POST", "/transactions", {
        account_id: acc.id,
        title,
        amount: -7,
        date: monthStart.toISOString(),
        category_id: cat.id,
      });
    }

    await openAccount(page, acc.id, name);
    const ledger = page.getByRole("region", { name: "Ledger" });
    await expect(ledger).toContainText("Showing 1 to 100 of 107");
    await expect(ledger.getByRole("button", { name: /^Needle/ })).toHaveCount(0);

    const request = page.waitForRequest(
      (r) => r.url().includes("/transactions?") && r.url().includes(`category_id=${cat.id}`),
    );
    const rail = page.getByRole("complementary", { name: "Search and filter" });
    await rail.getByLabel("Category", { exact: true }).click();
    await page.getByRole("option", { name: cat.name }).click();
    const sent = new URL((await request).url()).searchParams;
    expect(sent.get("account_id")).toBe(acc.id);

    await expect(ledger).toContainText("Showing 1 to 2 of 2");
    await expect(ledger.getByRole("button", { name: "Needle one", exact: true })).toBeVisible();
    await expect(ledger.getByRole("button", { name: "Needle two", exact: true })).toBeVisible();

    await removeAccount(page, acc.id);
    await removeCategory(page, cat.id);
  });

  test("an unknown account shows an error with a way back", async ({
    authenticatedPage: page,
  }) => {
    await page.goto("/accounts/00000000-0000-0000-0000-000000000000");
    await expect(page.getByText("Couldn't load this account")).toBeVisible();
    await page.getByRole("link", { name: "Back to accounts" }).click();
    await expect(page).toHaveURL(/\/accounts$/);
  });

  test("the TrueLayer callback lands back on the account with a toast", async ({
    authenticatedPage: page,
  }) => {
    const name = uniqueName("E2E Bank");
    const acc = await createAccount(page, name, { type: "CHECKING" });
    await openAccount(page, acc.id, name);

    // What the Connect flow stores before leaving for TrueLayer.
    await page.evaluate(
      (id) => sessionStorage.setItem("moc.bankConnect.accountId", id),
      acc.id,
    );
    await page.goto("/settings?bank_connected=true");
    await expect(page).toHaveURL(new RegExp(`/accounts/${acc.id}$`));
    await expect(page.getByText("Bank connected", { exact: true }).first()).toBeVisible();

    await removeAccount(page, acc.id);
  });
});
