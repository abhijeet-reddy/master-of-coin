import type { Page } from "@playwright/test";
import { test, expect } from "../../fixtures/test-fixtures";
import {
  collectConsoleErrors,
  expectNoConsoleErrors,
} from "../../helpers/assertions";
import {
  allAccounts,
  createSplitTx,
  getPerson,
  openPeople,
  openPerson,
  personRow,
  spendAccount,
} from "../../helpers/people";
import {
  createDebtTx,
  createPerson,
  openLedger,
  tag,
} from "../../helpers/transactions";

/**
 * There is no "Settle up" (#347). A repayment is the bank transaction with a split, and a
 * debt written off with no payment is a transaction someone else paid.
 */

async function openAdd(page: Page) {
  await openLedger(page);
  await page.getByRole("button", { name: "Add transaction", exact: true }).first().click();
  const dialog = page.getByRole("dialog", { name: "Add transaction" });
  await expect(dialog).toBeVisible();
  return dialog;
}

const balancePanel = (page: Page) => page.getByRole("region", { name: "Balance" });

test.describe("Repayments", () => {
  test("nothing offers to settle, with a debt or without one", async ({
    authenticatedPage: page,
  }) => {
    const person = await createPerson(page, tag("E2E owing "));
    await createSplitTx(page, person.id, tag("E2E split "), 40, 20);
    await openPeople(page, `q=${encodeURIComponent(person.name)}`);

    await personRow(page, person.name)
      .getByRole("button", { name: `Actions for ${person.name}` })
      .click();
    await expect(page.getByRole("menuitem", { name: "Edit" })).toBeVisible();
    await expect(page.getByRole("menuitem", { name: /settle/i })).toHaveCount(0);
    await page.keyboard.press("Escape");

    await openPerson(page, person.id, person.name);
    await expect(balancePanel(page)).toContainText("Owes you");
    await expect(page.getByRole("button", { name: /^settle up/i })).toHaveCount(0);
  });

  test("money in with a split pays part of a debt back", async ({ authenticatedPage: page }) => {
    const errors = collectConsoleErrors(page);
    const person = await createPerson(page, tag("E2E repays "));
    const title = tag("E2E transfer from ");
    await createSplitTx(page, person.id, tag("E2E split "), 60, 30);
    const account = await spendAccount(page);

    const d = await openAdd(page);
    await d.getByRole("radio", { name: "Money in" }).check();
    await d.getByLabel("Account").click();
    await page.getByRole("option", { name: new RegExp(`^${account.name}`) }).first().click();
    await d.getByLabel("Title").fill(title);
    await d.getByLabel("Amount").fill("10");
    await d.getByRole("switch", { name: "Split with others" }).click();
    await d.getByRole("button", { name: "Add person" }).click();
    await d.getByRole("combobox", { name: "Person 1" }).click();
    await page.getByRole("option", { name: person.name }).click();
    await d.getByLabel("Owes").fill("10");
    await d.getByRole("button", { name: "Add transaction" }).click();
    await expect(d).toBeHidden();

    await openPerson(page, person.id, person.name);
    await expect(balancePanel(page)).toContainText("Owes you");
    await expect(balancePanel(page)).toContainText("20.00");
    const debts = (await getPerson(page, person.id)).debts;
    expect(debts).toEqual([
      { currency: account.currency, owes_me: "30.00", i_owe: "10.00", net: "20.00" },
    ]);
    expectNoConsoleErrors(errors);
  });

  test("a debt is written off without touching an account", async ({
    authenticatedPage: page,
  }) => {
    const person = await createPerson(page, tag("E2E let off "));
    await createSplitTx(page, person.id, tag("E2E split "), 50, 25);
    const balances = async () =>
      (await allAccounts(page))
        .filter((a) => a.account_type !== "DEBT")
        .map((a) => [a.id, a.balance]);
    const before = await balances();

    const d = await openAdd(page);
    await d.getByRole("radio", { name: "Someone else" }).check();
    await d.getByLabel("Paid by").click();
    await page.getByRole("option", { name: person.name }).click();
    await d.getByLabel("Title").fill(tag("E2E written off "));
    await d.getByLabel("Amount").fill("25");
    await d.getByRole("button", { name: "Add transaction" }).click();
    await expect(d).toBeHidden();

    await openPerson(page, person.id, person.name);
    await expect(balancePanel(page)).toContainText("Settled up");
    expect(await balances()).toEqual(before);
  });

  test("a debt the user owes shows as owed until it is paid back", async ({
    authenticatedPage: page,
  }) => {
    const person = await createPerson(page, tag("E2E lender "));
    await createDebtTx(page, person.id, tag("E2E they paid "), -40);
    await openPerson(page, person.id, person.name);
    await expect(balancePanel(page)).toContainText("You owe");

    // Money out, all of it for them.
    await createSplitTx(page, person.id, tag("E2E paid back "), 40, 40);
    await openPerson(page, person.id, person.name);
    await expect(balancePanel(page)).toContainText("Settled up");
  });
});
