import type { Locator } from "@playwright/test";
import { test, expect } from "../../fixtures/test-fixtures";
import {
  collectConsoleErrors,
  expectNoConsoleErrors,
} from "../../helpers/assertions";
import {
  createDebtTx,
  createPerson,
  createTx,
  openLedger,
  rowButton,
  tag,
} from "../../helpers/transactions";

/**
 * The Split section of a transaction's detail says who owes whom (#380). It read
 * "<name> owes you" on every line, also on a bill that person paid.
 */

async function expectLines(detail: Locator, lines: [string, string][]) {
  const split = detail.getByRole("region", { name: "Split" });
  await expect(split.locator("dt")).toHaveText(lines.map(([label]) => label));
  for (const [i, [, amount]] of lines.entries()) {
    await expect(split.locator("dd").nth(i)).toContainText(amount);
  }
}

test("a bill someone else paid says you owe them, in the drawer and on its page (#380)", async ({
  authenticatedPage: page,
}) => {
  const errors = collectConsoleErrors(page);
  const run = tag("");
  const robin = await createPerson(page, `Robin ${run}`);
  const tx = await createDebtTx(page, robin.id, `Trip ${run}`, -20000, "EUR");
  const lines: [string, string][] = [
    ["Your share", "20,000.00"],
    [`You owe ${robin.name}`, "20,000.00"],
  ];

  await openLedger(page, `q=${run}`);
  await rowButton(page, tx.title).click();
  await expectLines(page.getByRole("dialog").getByRole("article", { name: tx.title }), lines);

  await page.goto(`/transactions/${tx.id}`);
  await expectLines(page.getByRole("article", { name: tx.title }), lines);
  expectNoConsoleErrors(errors);
});

test("money in is worded as paid back, and a bill you paid as owed to you (#380)", async ({
  authenticatedPage: page,
}) => {
  const run = tag("");
  const robin = await createPerson(page, `Robin ${run}`);
  const splits = [{ person_id: robin.id, amount: 40 }];
  const repayment = await createTx(page, `Repayment ${run}`, 100, { splits });
  const dinner = await createTx(page, `Dinner ${run}`, -100, { splits });

  await page.goto(`/transactions/${repayment.id}`);
  await expectLines(page.getByRole("article", { name: repayment.title }), [
    ["The rest is yours", "60.00"],
    [`${robin.name} paid you back`, "40.00"],
    ["Total", "100.00"],
  ]);

  await page.goto(`/transactions/${dinner.id}`);
  await expectLines(page.getByRole("article", { name: dinner.title }), [
    ["You", "60.00"],
    [`${robin.name} owes you`, "40.00"],
    ["Total", "100.00"],
  ]);
});
