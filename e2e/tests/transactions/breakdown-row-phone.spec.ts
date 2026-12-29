import { test, expect } from "../../fixtures/test-fixtures";
import { api } from "../../helpers/api";
import {
  collectConsoleErrors,
  expectNoConsoleErrors,
} from "../../helpers/assertions";
import {
  createPerson,
  openLedger,
  rowButton,
  tag,
} from "../../helpers/transactions";

/**
 * The expense breakdown in the edit dialog (#218). On phones the name shared
 * its line with two amounts, so it was cut along with its You and Paid badges.
 */

const LONG_WORD = "Wolfeschlegelsteinhausenbergerdorffwelchevoralternwaren";

for (const { width, stacked } of [
  { width: 320, stacked: true },
  { width: 390, stacked: true },
  { width: 440, stacked: true },
  { width: 441, stacked: false },
  { width: 1280, stacked: false },
]) {
  test(`the expense breakdown shows whole names at ${width}px (#218)`, async ({
    authenticatedPage: page,
  }) => {
    const errors = collectConsoleErrors(page);
    const title = tag("Breakdown ");
    const payer = await createPerson(page, tag("Payer "));
    await api(page, "POST", "/debt-transactions", {
      payer_person_id: payer.id,
      title,
      amount: -30,
      date: new Date().toISOString(),
      total_cost: 90,
      expense_participants: [
        // Owes the transaction's amount, so this is the user: You and Paid.
        { name: "Abhi Reddy", paid_share: "10.00", owed_share: "30.00" },
        { name: "Arya Stark", paid_share: "80.00", owed_share: "35.00" },
        { name: LONG_WORD, paid_share: "0.00", owed_share: "25.00" },
      ],
    });
    await page.setViewportSize({ width, height: 700 });
    await openLedger(page, `q=${encodeURIComponent(title)}`);
    await rowButton(page, title).click();
    await page.getByRole("button", { name: "Edit" }).click();
    const d = page.getByRole("dialog", { name: "Edit transaction" });

    for (const [name, badges] of [
      ["Abhi Reddy", ["You", "Paid"]],
      ["Arya Stark", ["Paid"]],
      [LONG_WORD, []],
    ] as const) {
      const label = d.getByText(name, { exact: true });
      const cell = label.locator("..");
      const paid = cell.locator("..").getByLabel("Paid");
      const owes = cell.locator("..").getByLabel("Owes");
      await expect(cell).toHaveText([name, ...badges].join(""));

      // Polled: the row slides in.
      await expect(async () => {
        // Nothing in the name's cell is wider than the cell.
        expect(
          await cell.evaluate((el) => el.scrollWidth - el.clientWidth),
        ).toBeLessThanOrEqual(0);
        const [c, p, o] = await Promise.all(
          [cell, paid, owes].map(async (l) => (await l.boundingBox())!),
        );
        if (stacked) expect(p.y).toBeGreaterThanOrEqual(c.y + c.height);
        else expect(p.x).toBeGreaterThanOrEqual(c.x + c.width);
        expect(o.x).toBeGreaterThanOrEqual(p.x + p.width);
        expect(o.x + o.width).toBeLessThanOrEqual(width);
      }).toPass({ timeout: 5000 });
    }

    expectNoConsoleErrors(errors);
  });
}
