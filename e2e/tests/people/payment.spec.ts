import type { Page } from "@playwright/test";
import { test, expect } from "../../fixtures/test-fixtures";
import { api } from "../../helpers/api";
import { collectConsoleErrors, expectNoConsoleErrors } from "../../helpers/assertions";
import { createSplitTx, getPerson, spendAccount } from "../../helpers/people";
import {
  createPerson,
  createTx,
  openLedger,
  rowButton,
  tag,
  type TxData,
} from "../../helpers/transactions";

/** Money between the user and other people (#364): who paid, and whose balance it settles. */

const SIZES = [
  { name: "desktop", width: 1280, height: 860 },
  { name: "phone", width: 390, height: 844 },
];

type Payment = TxData & {
  payment: { person_id: string | null } | null;
  splits?: { person_id: string; amount: string }[];
};

const form = (page: Page) =>
  page.getByRole("dialog", { name: /Add transaction|Edit transaction|Mark as payment/ });

async function openPayment(page: Page) {
  const account = await spendAccount(page);
  await openLedger(page);
  await page.getByRole("button", { name: "Add transaction", exact: true }).first().click();
  const d = form(page);
  await d.getByRole("radio", { name: "Payment" }).check();
  await d.getByRole("combobox", { name: "Into account" }).click();
  await page.getByRole("option", { name: new RegExp(`^${account.name}`) }).first().click();
  return d;
}

async function pick(page: Page, label: string, person: string) {
  await form(page).getByRole("combobox", { name: label }).click();
  await page.getByPlaceholder("Search people").fill(person);
  await page.getByRole("option", { name: person }).click();
}

/** From the row's menu; phones have no menu, so there it is in the drawer. */
async function rowAction(page: Page, title: string, action: "Edit" | "Delete" | "Mark as payment") {
  const drawer = page.getByRole("dialog").filter({ has: page.getByRole("article") });
  await expect(rowButton(page, title).or(drawer)).toBeVisible();
  const menu = page.getByRole("button", { name: `More actions for ${title}` });
  if (await menu.isVisible()) {
    await menu.click();
    await page.getByRole("menuitem", { name: action }).click();
    return;
  }
  if (!(await drawer.isVisible())) await rowButton(page, title).click();
  await drawer
    .getByRole("button", { name: action === "Delete" ? "Delete transaction" : action, exact: true })
    .click();
}

const net = async (page: Page, id: string) =>
  Number((await getPerson(page, id)).debts?.[0]?.net ?? 0);

const byTitle = async (page: Page, title: string) =>
  (
    await api<Payment[]>(page, "GET", `/transactions?search=${encodeURIComponent(title)}`)
  ).filter((t) => t.title === title);

for (const size of SIZES) {
  test.describe(`Payments, ${size.name}`, () => {
    test.use({ viewport: { width: size.width, height: size.height } });

    test("one person settles their own balance", async ({ authenticatedPage: page }) => {
      const errors = collectConsoleErrors(page);
      const person = await createPerson(page, tag("E2E payer "));
      await createSplitTx(page, person.id, tag("E2E dinner "), 60, 30);

      const d = await openPayment(page);
      await d.getByRole("button", { name: "Add transaction" }).click();
      await expect(d.getByText("Pick who sent it")).toBeVisible();
      await expect(d.getByRole("combobox", { name: "From" })).toBeFocused();

      await pick(page, "From", person.name);
      const title = `Payment from ${person.name}`;
      await expect(d.getByLabel("Amount")).toHaveValue("30.00");
      await expect(d.getByLabel("Title")).toHaveValue(title);
      await expect(d.getByLabel("Category")).toHaveCount(0);
      const change = d.getByRole("group", { name: new RegExp(person.name) });
      await expect(change).toContainText(/owes you.*30\.00.*settled/s);
      await d.getByRole("button", { name: "Add transaction" }).click();
      await expect(d).toBeHidden();

      expect(await net(page, person.id)).toBe(0);
      const [saved] = await byTitle(page, title);
      expect(saved.payment).toEqual({ person_id: person.id });
      await expect(rowButton(page, title)).toBeVisible();
      expectNoConsoleErrors(errors);
    });

    test("several are settled only when all of it is assigned", async ({
      authenticatedPage: page,
    }) => {
      const sender = await createPerson(page, tag("E2E sender "));
      const other = await createPerson(page, tag("E2E other "));
      await createSplitTx(page, sender.id, tag("E2E dinner "), 60, 20);
      await createSplitTx(page, other.id, tag("E2E dinner "), 60, 40);

      const d = await openPayment(page);
      await pick(page, "From", sender.name);
      await d.getByLabel("Amount").fill("70");
      await d.getByRole("button", { name: "Someone else, or several" }).click();
      await pick(page, "Person 2", other.name);
      await d.getByRole("button", { name: "Add transaction" }).click();
      await expect(d.getByText(/10\.00 left to assign/)).toBeInViewport();
      expect(await byTitle(page, `Payment from ${sender.name}`)).toHaveLength(0);

      await d.getByLabel("Amount").first().fill("60");
      await expect(d.getByText("All assigned")).toBeVisible();
      await d.getByRole("button", { name: "Add transaction" }).click();
      await expect(d).toBeHidden();
      expect(await net(page, sender.id)).toBe(0);
      expect(await net(page, other.id)).toBe(0);
    });

    test("a transaction is marked, edited, deleted, restored and turned back", async ({
      authenticatedPage: page,
    }) => {
      const person = await createPerson(page, tag("E2Emark"));
      const title = `Transfer from ${person.name.toUpperCase()}`;
      const tx = await createTx(page, title, 25);
      await openLedger(page, `q=${encodeURIComponent(person.name)}`);

      await rowAction(page, title, "Mark as payment");
      const d = form(page);
      await expect(d.getByText(`The title mentions ${person.name}.`)).toBeVisible();
      await expect(d.getByRole("combobox", { name: "From" })).toContainText("Pick a person");
      await d.getByRole("button", { name: `Use ${person.name}` }).click();
      await d.getByRole("button", { name: "Mark as payment" }).click();
      await expect(d).toBeHidden();
      expect((await byTitle(page, title)).map((t) => t.id)).toEqual([tx.id]);
      expect(await net(page, person.id)).toBe(-25);

      await rowAction(page, title, "Edit");
      await expect(d.getByRole("radio", { name: "Payment" })).toBeChecked();
      await d.getByLabel("Amount").fill("15");
      await d.getByRole("button", { name: "Save changes" }).click();
      await expect(d).toBeHidden();
      expect(await net(page, person.id)).toBe(-15);

      await rowAction(page, title, "Delete");
      await page.getByRole("button", { name: /^Delete/ }).last().click();
      await expect(page.getByText("Transaction deleted", { exact: true })).toBeVisible();
      expect(await net(page, person.id)).toBe(0);
      await page.getByRole("button", { name: "Undo" }).click();
      await expect(page.getByText("Transaction restored", { exact: true })).toBeVisible();
      expect(await net(page, person.id)).toBe(-15);

      // The toasts of the saves above cover the row on a phone.
      await openLedger(page, `q=${encodeURIComponent(person.name)}`);
      await rowAction(page, title, "Edit");
      await d.getByRole("radio", { name: "Income" }).check();
      await expect(d.getByLabel("Category")).toBeVisible();
      await d.getByRole("button", { name: "Save changes" }).click();
      await expect(d).toBeHidden();
      expect(await net(page, person.id)).toBe(0);
      expect((await byTitle(page, title))[0].payment).toBeNull();
    });
  });
}
