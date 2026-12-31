import type { Page } from "@playwright/test";
import { test, expect } from "../../fixtures/test-fixtures";
import { collectConsoleErrors, expectNoConsoleErrors } from "../../helpers/assertions";
import { openAccount, openAccounts, removeAccount, uniqueName } from "../../helpers/accounts";

/** Vesting schedules (#379): nothing is added until the user says how many units arrived. */

const API = process.env.E2E_API ?? "/api/v1";

async function send<T>(page: Page, method: "POST" | "PUT", path: string, data: unknown) {
  if (page.url() === "about:blank") await openAccounts(page);
  const token = await page.evaluate(() => localStorage.getItem("auth_token"));
  const res = await page.request.fetch(`${API}${path}`, {
    method,
    headers: { Authorization: `Bearer ${token}` },
    data,
  });
  expect(res.ok(), `${method} ${path}: ${res.status()}`).toBeTruthy();
  return (await res.json()) as T;
}

const daysAgo = (n: number) =>
  new Date(Date.now() - n * 86_400_000).toISOString().slice(0, 10);

/** 10 units at 50.00 and 25.00 cash, with 20 units due on each of these days. */
async function withVests(page: Page, name: string, days: string[]) {
  const symbol =
    "V" + Array.from({ length: 6 }, () => "ABCDEFGHJK"[Math.floor(Math.random() * 10)]).join("");
  const holding = {
    symbol,
    exchange: "US",
    name: "Northwind Inc",
    kind: "STOCK",
    price_currency: "USD",
    units: "10",
    price: "50",
  };
  const account = await send<{ id: string }>(page, "POST", "/accounts", {
    name,
    account_type: "INVESTMENT",
    currency: "USD",
    units: { cash: "25", holdings: [holding] },
  });
  if (days.length) {
    const token = await page.evaluate(() => localStorage.getItem("auth_token"));
    const res = await page.request.get(`${API}/accounts/${account.id}/holdings`, {
      headers: { Authorization: `Bearer ${token}` },
    });
    const { holdings } = (await res.json()) as { holdings: { id: string }[] };
    await send(page, "PUT", `/holdings/${holdings[0].id}/vests`, {
      vests: days.map((day) => ({ day, units: "20" })),
    });
  }
  return { id: account.id, symbol };
}

for (const [device, width, height] of [
  ["desktop", 1280, 800],
  ["phone", 390, 844],
  ["small phone", 320, 640],
] as const) {
  test(`confirming 11 of 20 adds 11 and sets the cash on a ${device}`, async ({
    authenticatedPage: page,
  }) => {
    await page.setViewportSize({ width, height });
    const errors = collectConsoleErrors(page);
    const name = uniqueName("E2E Vest");
    const { id, symbol } = await withVests(page, name, [daysAgo(1)]);

    // The warning is on the accounts page and on the account.
    await openAccounts(page);
    const banner = page.getByRole("region", { name: "Vests to confirm" });
    await expect(banner).toContainText(name);
    await openAccount(page, id, name);
    await expect(banner).toContainText("20 units");
    const summary = page.getByRole("region", { name: "Account" }).first();
    await expect(summary).toContainText("$525.00");
    const unvested = page.getByRole("region", { name: "Unvested" });
    await expect(unvested).toContainText("Not in your balance or net worth");

    await banner.getByRole("button", { name: new RegExp(`Confirm units of ${symbol}`) }).click();
    const dialog = page.getByRole("dialog");
    // The number is never guessed.
    await expect(dialog.getByLabel("Units you received")).toHaveValue("");
    await dialog.getByRole("button", { name: "Add units" }).click();
    await expect(dialog.getByText("Enter the number of units you received")).toBeVisible();
    await dialog.getByLabel("Units you received").fill("11");
    await expect(dialog.getByText(/Recorded: \$25\.00/)).toBeVisible();
    await dialog.getByLabel("Cash in the account now").fill("40.00");
    await expect
      .poll(() => dialog.evaluate((el) => el.scrollWidth - el.clientWidth))
      .toBeLessThanOrEqual(0);
    await dialog.getByRole("button", { name: "Add units" }).dblclick();
    await expect(dialog).toBeHidden();

    // 21 x 50.00 + 40.00, not + 65.00, and once only.
    await expect(summary).toContainText("$1,090.00");
    await expect(banner).toHaveCount(0);
    await expect(page.getByRole("region", { name: "Unit changes" })).toContainText(
      `Vested, ${symbol}`,
    );
    await expect(page.getByRole("region", { name: "Ledger" })).toContainText(/no transactions/i);
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth - innerWidth),
    ).toBeLessThanOrEqual(0);
    expectNoConsoleErrors(errors);
    await removeAccount(page, id);
  });
}

test("missed vests are listed apart, each answered on its own", async ({
  authenticatedPage: page,
}) => {
  const name = uniqueName("E2E Missed");
  const { id } = await withVests(page, name, [daysAgo(40), daysAgo(10)]);
  await openAccount(page, id, name);
  const rows = page.getByRole("region", { name: "Vests to confirm" }).getByRole("listitem");
  await expect(rows).toHaveCount(2);

  await rows.first().getByRole("button").click();
  await page.getByRole("dialog").getByRole("radio", { name: /Didn't vest/ }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Remove from schedule" }).click();
  await expect(rows).toHaveCount(1);

  await rows.first().getByRole("button").click();
  await page.getByRole("dialog").getByRole("radio", { name: /Not yet/ }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Ask me later" }).click();
  await expect(rows).toHaveCount(0);
  // Still unvested, and still not in the balance.
  await expect(page.getByRole("region", { name: "Unvested" })).toContainText("20 units");
  await expect(page.getByRole("region", { name: "Account" }).first()).toContainText("$525.00");
  await removeAccount(page, id);
});

test("vest dates can be added, changed and removed", async ({ authenticatedPage: page }) => {
  const name = uniqueName("E2E Schedule");
  const { id } = await withVests(page, name, []);
  await openAccount(page, id, name);
  const unvested = page.getByRole("region", { name: "Unvested" });
  await unvested.getByRole("button", { name: "Add schedule" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("button", { name: "Add a date" }).click();
  await dialog.getByRole("button", { name: "Save schedule" }).click();
  await expect(dialog.getByRole("alert")).toContainText("Enter the units for every date");
  await dialog.getByPlaceholder("Units").fill("20");
  // The next date repeats the units.
  await dialog.getByRole("button", { name: "Add a date" }).click();
  await expect(dialog.getByText("2 dates, 40 units in total")).toBeVisible();
  await dialog.getByRole("button", { name: "Save schedule" }).click();
  await expect(dialog).toBeHidden();
  await expect(unvested).toContainText("40 units");

  await unvested.getByRole("button", { name: "Edit schedule" }).click();
  await dialog.getByRole("button", { name: /^Remove / }).first().click();
  await dialog.getByPlaceholder("Units").fill("18");
  await dialog.getByRole("button", { name: "Save schedule" }).click();
  await expect(dialog).toBeHidden();
  await expect(unvested).toContainText("18 units");
  await expect(page.getByRole("region", { name: "Account" }).first()).toContainText("$525.00");
  await removeAccount(page, id);
});
