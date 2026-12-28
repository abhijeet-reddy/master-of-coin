import { test, expect } from "../../fixtures/test-fixtures";
import {
  collectConsoleErrors,
  expectNoConsoleErrors,
} from "../../helpers/assertions";
import {
  createAccount,
  openAccounts,
  removeAccount,
  uniqueName,
} from "../../helpers/accounts";

/**
 * The Assets and Liabilities figures in "Total balance" (#203). Three equal
 * cells were narrower than a five-digit amount at 1280px, so the last digit was
 * cut off. The amounts here are longer still, and go below that width too.
 */
test("the totals show the full amount at every width (#203)", async ({
  authenticatedPage: page,
}) => {
  const errors = collectConsoleErrors(page);
  const made = [
    await createAccount(page, uniqueName("E2E Big"), { balance: 1234567.89 }),
    await createAccount(page, uniqueName("E2E Owed"), {
      type: "CREDIT_CARD",
      balance: -234567.89,
    }),
  ];

  try {
    await openAccounts(page);
    const totals = page.getByLabel("Totals", { exact: true });

    for (const width of [320, 360, 761, 1181, 1280, 1440, 1920]) {
      await page.setViewportSize({ width, height: 800 });
      for (const label of ["Assets", "Liabilities"]) {
        const value = totals
          .getByRole("term")
          .filter({ hasText: label })
          .locator("xpath=following-sibling::dd[1]");
        // Polled: the figure counts up when the page opens.
        await expect(async () => {
          const { digits, lost } = await value.evaluate((dd) => {
            const figure = dd.querySelector("data")!;
            const text = document.createRange();
            text.selectNodeContents(figure);
            return {
              digits: figure.textContent!.replace(/\D/g, "").length,
              lost:
                text.getBoundingClientRect().right -
                dd.getBoundingClientRect().right,
            };
          });
          expect(digits).toBeGreaterThanOrEqual(8);
          expect(lost, `${label} at ${width}px`).toBeLessThanOrEqual(0.5);
        }).toPass({ timeout: 5000 });
      }
    }
    expectNoConsoleErrors(errors);
  } finally {
    for (const acc of made) await removeAccount(page, acc.id);
  }
});
