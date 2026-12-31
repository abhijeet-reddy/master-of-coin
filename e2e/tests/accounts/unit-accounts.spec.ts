import type { Locator, Page } from "@playwright/test";
import { test, expect } from "../../fixtures/test-fixtures";
import { collectConsoleErrors, expectNoConsoleErrors } from "../../helpers/assertions";
import {
  card,
  createAccount,
  listAccounts,
  openAccount,
  openAccounts,
  removeAccount,
  uniqueName,
} from "../../helpers/accounts";

/**
 * Investment accounts valued by units x market price (#418). The test user has no key for a
 * price source, so prices are typed; fetching them is tested in the backend.
 */

const SIZES = [
  ["desktop", 1280, 800],
  ["phone", 390, 844],
  ["small phone", 320, 640],
] as const;

/** A typed price is kept for its symbol, so every test needs a symbol of its own. */
const uniqueSymbol = () =>
  "E" + Array.from({ length: 6 }, () => "ABCDEFGHJK"[Math.floor(Math.random() * 10)]).join("");

/** Find a symbol, take the stock, and type its price. */
async function pickStock(dialog: Locator, symbol: string, price: string) {
  await dialog.getByLabel("Stock, fund or coin").fill(symbol);
  await dialog.getByRole("button", { name: "Find" }).click();
  await dialog.getByRole("radio", { name: new RegExp(`^${symbol}.*Stock`) }).click();
  await dialog.getByLabel("Price of one unit").fill(price);
}

async function openForm(page: Page, name: string): Promise<Locator> {
  await openAccounts(page);
  await page.getByRole("button", { name: "Add account" }).first().click();
  const dialog = page.getByRole("dialog", { name: "Add account" });
  await dialog.getByLabel("Name").fill(name);
  await dialog.getByRole("combobox", { name: /Type/ }).click();
  await page.getByRole("option", { name: "Investment" }).click();
  await dialog.getByRole("combobox", { name: /Currency/ }).click();
  await page.getByRole("option", { name: "USD" }).click();
  return dialog;
}

/** Nothing in the dialog or the page sticks out sideways. */
async function expectFits(target: Locator) {
  await expect
    .poll(() => target.evaluate((el) => el.scrollWidth - el.clientWidth))
    .toBeLessThanOrEqual(0);
}

for (const [device, width, height] of SIZES) {
  test(`10 units at 50 and 25 cash make 525 on a ${device}`, async ({
    authenticatedPage: page,
  }) => {
    await page.setViewportSize({ width, height });
    const errors = collectConsoleErrors(page);
    const name = uniqueName("E2E Units");
    const symbol = uniqueSymbol();
    const form = await openForm(page, name);
    await form.getByRole("radio", { name: /Units x market price/ }).click();
    await pickStock(form, symbol, "50");
    await form.getByLabel("Units you hold").fill("10");
    await form.getByLabel("Cash in the account").fill("25");
    await expect(form.getByText("$525.00")).toBeVisible();
    await expectFits(form);
    await form.getByRole("button", { name: "Create account" }).click();
    await expect(form).toBeHidden();
    await expect(card(page, name)).toContainText("$525.00");
    await expect(card(page, name)).toContainText(/Prices from/i);

    const acc = (await listAccounts(page)).find((a) => a.name === name)!;
    await openAccount(page, acc.id, name);
    const holdings = page.getByRole("region", { name: "Holdings" });
    await expect(holdings).toContainText("$500.00");
    await expect(holdings).toContainText("10 x $50.00");
    await expectFits(page.locator("main"));

    // Sell 4 for 200 into the cash: the total stays.
    await holdings.getByRole("button", { name: `Actions for ${symbol}` }).click();
    await page.getByRole("menuitem", { name: "Change units" }).click();
    const change = page.getByRole("dialog", { name: `Change ${symbol} units` });
    await change.getByRole("radio", { name: "Sold or moved out" }).click();
    await change.getByLabel("Units", { exact: true }).fill("4");
    await change.getByRole("switch").click();
    await change.getByLabel("Money received").fill("200");
    await expectFits(change);
    await change.getByRole("button", { name: "Save" }).click();
    await expect(change).toBeHidden();
    await expect(holdings).toContainText("6 x $50.00");
    await expect(holdings).toContainText("$225.00");
    await expect(page.getByRole("region", { name: "Unit changes" })).toContainText(`Sold, ${symbol}`);

    // The cash is a new total, not an amount to add.
    await holdings.getByRole("button", { name: "Correct cash" }).click();
    const cash = page.getByRole("dialog", { name: "Correct cash" });
    await cash.getByLabel("Cash in the account").fill("40");
    await cash.getByRole("button", { name: "Save" }).click();
    await expect(cash).toBeHidden();
    await expect(page.getByRole("region", { name: "Account" }).first()).toContainText("$340.00");
    await expect(page.getByRole("region", { name: "Ledger" })).toContainText(/no transactions/i);
    expectNoConsoleErrors(errors);
    await removeAccount(page, acc.id);
  });
}

test("a refused form names what is missing and moves there", async ({
  authenticatedPage: page,
}) => {
  const form = await openForm(page, uniqueName("E2E Refused"));
  await form.getByRole("radio", { name: /Units x market price/ }).click();
  await form.getByRole("button", { name: "Create account" }).click();
  await expect(form.getByText("Find what you hold, then pick it from the list")).toBeVisible();
  await expect(form.getByLabel("Stock, fund or coin")).toBeFocused();
});

test("an account can switch to units and back without losing its value", async ({
  authenticatedPage: page,
}) => {
  const name = uniqueName("E2E Switch");
  const acc = await createAccount(page, name, {
    type: "INVESTMENT",
    currency: "USD",
    balance: 300,
  });
  await openAccount(page, acc.id, name);
  // Entered by hand: the page is what it was before units existed.
  for (const panel of ["Balance history", "Provider", "Drift"])
    await expect(page.getByRole("region", { name: panel }).first()).toBeVisible();
  await expect(page.getByText(/Couldn't load|never valued/)).toHaveCount(0);
  await page.getByRole("button", { name: "Value by units" }).click();
  const start = page.getByRole("dialog", { name: "Value by units" });
  await pickStock(start, uniqueSymbol(), "20");
  await start.getByLabel("Units you hold").fill("20");
  await start.getByRole("button", { name: "Use units" }).click();
  await expect(start).toBeHidden();
  const summary = page.getByRole("region", { name: "Account" }).first();
  await expect(summary).toContainText("$400.00");
  await expect(page.getByRole("button", { name: "Update value" })).toHaveCount(0);

  await page.getByRole("button", { name: "Enter by hand instead" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Enter by hand" }).click();
  await expect(page.getByRole("button", { name: "Update value" })).toBeVisible();
  await expect(summary).toContainText("$400.00");
  // Its history still comes from the units it had.
  await expect(page.getByRole("region", { name: "Value history" })).toBeVisible();
  await removeAccount(page, acc.id);
});

test("the account form syncs from a provider the user picks", async ({
  authenticatedPage: page,
}) => {
  let sent: Record<string, unknown> | null = null;
  await page.route("**/api/v1/investment-providers", (route) => {
    if (route.request().method() !== "POST") return route.continue();
    sent = route.request().postDataJSON() as Record<string, unknown>;
    return route.fulfill({ status: 201, json: { id: "p1", provider_type: "TRADING_212" } });
  });
  const name = uniqueName("E2E Provider");
  const form = await openForm(page, name);
  await expect(form.getByText(/Trading 212/)).toHaveCount(0);
  await form.getByRole("radio", { name: /Sync from a provider/ }).click();
  await expect(form.getByRole("combobox", { name: /Provider/ })).toContainText("Trading 212");
  await expect(form.getByText(/Invest and Stocks ISA accounts only/)).toBeVisible();
  await form.getByLabel("API key").fill("key");
  await form.getByLabel("API secret").fill("secret");
  await form.getByRole("button", { name: "Create account" }).click();
  await expect(form).toBeHidden();
  const acc = (await listAccounts(page)).find((a) => a.name === name)!;
  expect(sent).toMatchObject({
    account_id: acc.id,
    provider_type: "TRADING_212",
    api_key: "key",
    api_secret: "secret",
    environment: "live",
  });
  await removeAccount(page, acc.id);
});
