import { test, expect } from "../../fixtures/test-fixtures";
import {
  collectConsoleErrors,
  expectNoConsoleErrors,
} from "../../helpers/assertions";
import {
  createAccount,
  removeAccount,
  uniqueName,
} from "../../helpers/accounts";

/**
 * The header menu that shows every amount in one currency (#21). Rates and the
 * accounts summary are answered here, so the spec needs no rate service.
 */
test("the header menu converts the accounts page and goes back", async ({
  authenticatedPage: page,
}) => {
  const errors = collectConsoleErrors(page);
  const name = uniqueName("E2E Currency");
  const account = await createAccount(page, name, { balance: 200 });
  await page.route("**/api/v1/exchange-rates/into**", (route) => {
    const currency = new URL(route.request().url()).searchParams.get(
      "currency",
    );
    const rates = currency === "GBP" ? { EUR: "0.85" } : { GBP: "1.175" };
    return route.fulfill({ json: { currency, rates, missing: [] } });
  });
  await page.route("**/api/v1/accounts/summary**", (route) => {
    const currency =
      new URL(route.request().url()).searchParams.get("currency") ?? "EUR";
    const rate = currency === "GBP" ? 0.85 : 1;
    const total = String(200 * rate);
    return route.fulfill({
      json: {
        currency,
        net: total,
        assets: total,
        liabilities: "0",
        by_type: [{ account_type: "CHECKING", total }],
        missing_rates: [],
        accounts: [
          {
            id: account.id,
            name,
            account_type: "CHECKING",
            currency: "EUR",
            balance: 200,
            is_active: true,
            created_at: "2026-01-01T00:00:00Z",
            updated_at: "2026-01-01T00:00:00Z",
            converted_balance: total,
            rate: String(rate),
          },
        ],
      },
    });
  });

  try {
    await page.goto("/accounts");
    const card = page.getByRole("article", { name });
    const menu = page.getByRole("button", { name: /^Show amounts in/ });
    await expect(card).toContainText("€200.00");

    await menu.click();
    await page.getByRole("menuitemradio", { name: /^GBP/ }).click();
    await expect(card).toContainText("£170.00");
    await expect(card).toContainText("from €200.00 at 0.8500");
    await expect(menu).toHaveAccessibleName("Show amounts in: British Pound");

    // Kept across a reload, and never pushed out of a phone's header.
    await page.reload();
    await expect(card).toContainText("£170.00");
    for (const width of [320, 390, 768]) {
      await page.setViewportSize({ width, height: 800 });
      const box = await menu.boundingBox();
      expect(box!.x + box!.width).toBeLessThanOrEqual(width);
      expect(box!.width).toBeGreaterThanOrEqual(44);
    }

    await menu.click();
    await page.getByRole("menuitemradio", { name: /^Original/ }).click();
    await expect(card).toContainText("€200.00");
    await expect(card).not.toContainText("£");
    expectNoConsoleErrors(errors);
  } finally {
    await removeAccount(page, account.id);
  }
});
