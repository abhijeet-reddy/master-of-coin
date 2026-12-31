import { test, expect } from "../../fixtures/test-fixtures";
import {
  collectConsoleErrors,
  expectNoConsoleErrors,
} from "../../helpers/assertions";
import { api } from "../../helpers/api";
import {
  createDebtTx,
  createPerson,
  createTx,
  ledger,
  openLedger,
  rowButton,
  tag,
} from "../../helpers/transactions";

/**
 * Debt transactions (someone else paid), UI v2. The row and the detail say
 * "Paid by <name>" in words, never colour alone; regular expenses do not.
 * The People page views are covered by the People specs.
 */

async function debtFixture(page: import("@playwright/test").Page) {
  const person = await createPerson(page, tag("Payer "));
  const title = tag("E2E shared lunch ");
  const tx = await createDebtTx(page, person.id, title, -100);
  return { person, title, tx };
}

test.describe("Debt amount display", () => {
  test("the row names the payer and shows the amount", async ({
    authenticatedPage: page,
  }) => {
    const errors = collectConsoleErrors(page);
    const { person, title } = await debtFixture(page);
    await openLedger(page, `q=${encodeURIComponent(title)}`);

    await expect(rowButton(page, title)).toBeVisible();
    await expect(ledger(page)).toContainText(`Paid by ${person.name}`);
    await expect(ledger(page)).toContainText("100.00");
    expectNoConsoleErrors(errors);
  });

  test("recent activity and Trash name the payer too (#381)", async ({
    authenticatedPage: page,
  }) => {
    const { person, title, tx } = await debtFixture(page);
    await page.goto("/");
    const activity = page
      .getByRole("region", { name: "Recent activity" })
      .getByRole("row")
      .filter({ hasText: title });
    await expect(activity).toContainText(`Paid by ${person.name}`);
    await expect(activity).not.toContainText("Unknown account");

    await api(page, "DELETE", `/transactions/${tx.id}`);
    await page.goto("/trash");
    const trashed = page.getByRole("listitem", { name: title, exact: true });
    await expect(trashed).toContainText(`Paid by ${person.name}`);
    await expect(trashed).not.toContainText("Unknown account");
  });

  test("a long payer's name wraps in recent activity and Trash (#381)", async ({
    authenticatedPage: page,
  }) => {
    const person = await createPerson(page, tag("W".repeat(50)));
    const kept = tag("E2E long payer ");
    const gone = tag("E2E long payer gone ");
    await createDebtTx(page, person.id, kept, -100);
    const tx = await createDebtTx(page, person.id, gone, -100);
    await api(page, "DELETE", `/transactions/${tx.id}`);

    for (const [path, row] of [
      ["/", page.getByRole("region", { name: "Recent activity" }).getByRole("row").filter({ hasText: kept })],
      ["/trash", page.getByRole("listitem", { name: gone, exact: true })],
    ] as const) {
      await page.goto(path);
      for (const width of [1280, 768, 390, 320]) {
        await page.setViewportSize({ width, height: 900 });
        await expect(row).toBeVisible();
        // How far the name or the amount runs past the panel the row sits in.
        await expect(async () => {
          const past = await row.evaluate((el) => {
            const edge = el.closest("section, ul")!.getBoundingClientRect().right;
            const range = document.createRange();
            range.selectNodeContents(el);
            return Math.max(...[...range.getClientRects()].map((r) => r.right)) - edge;
          });
          expect(past, `${path} at ${width}px`).toBeLessThanOrEqual(0.5);
        }).toPass({ timeout: 5000 });
      }
    }
  });

  test("paid=only lists it, paid=exclude hides it", async ({
    authenticatedPage: page,
  }) => {
    const { title } = await debtFixture(page);
    await openLedger(page, `q=${encodeURIComponent(title)}&paid=only`);
    await expect(rowButton(page, title)).toBeVisible();
    await openLedger(page, `q=${encodeURIComponent(title)}&paid=exclude`);
    await expect(rowButton(page, title)).toBeHidden();
  });

  test("the detail page shows who paid", async ({ authenticatedPage: page }) => {
    const { person, title, tx } = await debtFixture(page);
    await page.goto(`/transactions/${tx.id}`);
    const detail = page.getByRole("article", { name: title });
    await expect(detail).toBeVisible();
    await expect(detail).toContainText("100.00");
    await expect(detail.getByText("Paid by", { exact: true })).toBeVisible();
    await expect(detail).toContainText(person.name);
  });

  test("a foreign one keeps its own currency (#350)", async ({
    authenticatedPage: page,
  }) => {
    const person = await createPerson(page, tag("Payer "));
    const title = tag("E2E Goa trip ");
    const tx = await createDebtTx(page, person.id, title, -20000, "INR");
    await openLedger(page, `q=${encodeURIComponent(title)}`);
    await expect(rowButton(page, title)).toBeVisible();
    await expect(ledger(page)).toContainText("₹20,000.00");
    await expect(ledger(page)).not.toContainText("€20,000.00");

    await page.goto(`/transactions/${tx.id}`);
    const detail = page.getByRole("article", { name: title });
    await expect(detail).toContainText("₹20,000.00");
    await expect(detail).not.toContainText("€20,000.00");
  });

  test("a regular expense has no payer badge", async ({
    authenticatedPage: page,
  }) => {
    const title = tag("E2E regular ");
    await createTx(page, title, -75);
    await openLedger(page, `q=${encodeURIComponent(title)}`);
    await expect(rowButton(page, title)).toBeVisible();
    await expect(ledger(page)).not.toContainText("Paid by");
  });
});
