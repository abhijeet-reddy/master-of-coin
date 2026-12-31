import { test, expect } from "../../fixtures/test-fixtures";
import { createAccount, openAccount, removeAccount, uniqueName } from "../../helpers/accounts";

/**
 * Connecting Trading 212 (#390): the dialog says which accounts it covers, and a refusal is
 * in view. The refusal itself is stubbed; the rule is tested in the backend.
 */

const SCOPE = /Trading 212 syncs Invest and Stocks ISA accounts only\. If this is a crypto account/;
const REFUSAL = 'This Trading 212 account already feeds "Stocks".';

for (const [device, width, height] of [
  ["desktop", 1280, 800],
  ["phone", 390, 844],
  ["small phone", 320, 568],
] as const) {
  test(`the connect dialog names what Trading 212 covers on a ${device}`, async ({
    authenticatedPage: page,
  }) => {
    await page.setViewportSize({ width, height });
    await page.route("**/api/v1/investment-providers", (route) =>
      route.request().method() === "POST"
        ? route.fulfill({ status: 409, json: { error: REFUSAL } })
        : route.continue(),
    );
    const name = uniqueName("E2E Broker");
    const acc = await createAccount(page, name, { type: "INVESTMENT", balance: 50 });
    await openAccount(page, acc.id, name);
    await page.getByRole("button", { name: /^Connect/ }).first().click();

    const dialog = page.getByRole("dialog", { name: `Connect ${name}` });
    const scope = dialog.getByText(SCOPE);
    await expect(scope).toBeInViewport({ ratio: 1 });
    expect(await scope.evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(0);

    await dialog.getByLabel("API key").fill("key");
    await dialog.getByLabel("API secret").fill("secret");
    await dialog.getByRole("button", { name: "Connect Trading 212" }).click();
    await expect(dialog.getByRole("alert")).toHaveText(REFUSAL);
    await expect(dialog.getByRole("alert")).toBeInViewport({ ratio: 1 });

    await page.keyboard.press("Escape");
    await removeAccount(page, acc.id);
  });
}
