import { test, expect } from "../../fixtures/test-fixtures";
import { createAccount, openAccount, removeAccount, uniqueName } from "../../helpers/accounts";

/**
 * Connecting Zerodha (#425), up to its sign-in page and back. Zerodha itself is not called:
 * the address to sign in at is stubbed, and the reading of units is tested in the backend.
 */

const SIGN_IN = "**/api/v1/investment-providers/zerodha/sign-in";

for (const [device, width, height] of [
  ["desktop", 1280, 800],
  ["phone", 390, 844],
  ["small phone", 320, 568],
] as const) {
  test(`an INR account is sent to Zerodha and back on a ${device}`, async ({
    authenticatedPage: page,
  }) => {
    await page.setViewportSize({ width, height });
    const name = uniqueName("E2E Zerodha");
    const acc = await createAccount(page, name, { type: "INVESTMENT", currency: "INR" });
    let asked: unknown;
    await page.route(SIGN_IN, (route) => {
      asked = route.request().postDataJSON();
      return route.fulfill({
        json: { login_url: `/accounts/${acc.id}?zerodha=cancelled` },
      });
    });
    await openAccount(page, acc.id, name);
    await page.getByRole("button", { name: /^Connect/ }).first().click();

    const dialog = page.getByRole("dialog", { name: `Connect ${name}` });
    const url = dialog.getByText(/\/investment-providers\/zerodha\/callback$/);
    await url.scrollIntoViewIfNeeded();
    await expect(url).toBeVisible();
    expect(await dialog.evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(0);

    const go = dialog.getByRole("button", { name: "Continue to Zerodha" });
    await go.click();
    await expect(dialog.getByText("API key is required")).toBeVisible();
    await dialog.getByLabel("Coin").check();
    await dialog.getByLabel("API key").fill("key");
    await dialog.getByLabel("API secret").fill("secret");
    await go.click();

    await expect(page.getByText("The sign-in was not finished.").first()).toBeVisible();
    await expect(page).toHaveURL(new RegExp(`/accounts/${acc.id}$`));
    expect(asked).toEqual({
      account_id: acc.id,
      product: "COIN",
      api_key: "key",
      api_secret: "secret",
    });
    await removeAccount(page, acc.id);
  });
}
