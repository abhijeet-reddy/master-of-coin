import { test, expect } from "../../fixtures/test-fixtures";
import { api, tryApi } from "../../helpers/api";
import { collectConsoleErrors, expectNoConsoleErrors } from "../../helpers/assertions";
import { openReview } from "../../helpers/import";
import { tag } from "../../helpers/transactions";

/** Marking import rows as transfers in the review (#184), through a real CSV import. */

interface Tx {
  id: string;
  title: string;
  amount: string;
  transfer_info?: { linked_account_name: string };
}

for (const [size, viewport] of [
  ["desktop", { width: 1280, height: 800 }],
  ["phone", { width: 390, height: 844 }],
] as const) {
  test(`a row links to an existing transaction, another makes a new one (${size})`, async ({
    authenticatedPage: page,
  }) => {
    await page.setViewportSize(viewport);
    const errors = collectConsoleErrors(page);
    const run = tag("Move ");
    const other = await api<{ id: string }>(page, "POST", "/accounts", {
      name: `${run} pot`,
      account_type: "SAVINGS",
      currency: "EUR",
    });
    let imported: Tx[] = [];

    try {
      const titles = [`${run} linked`, `${run} new`, `${run} plain`];
      const { dialog, account, amounts, date } = await openReview(
        page,
        titles,
        other.id,
      );
      await api(page, "POST", "/transactions", {
        account_id: other.id,
        title: `${run} there already`,
        amount: Number(amounts[0]),
        date: date.toISOString(),
      });
      const importButton = dialog.getByRole("button", { name: "Import 3 rows" });
      const panel = (n: number) =>
        dialog.getByRole("group", { name: `Other side of the transfer, row ${n}` });
      const mark = async (n: number) => {
        await dialog.getByRole("button", { name: `Transfer, row ${n}` }).click();
        await panel(n).getByRole("combobox", { name: "To account" }).click();
        await page.getByRole("option", { name: `${run} pot` }).click();
      };

      await mark(1);
      await expect(panel(1).getByRole("radio")).toHaveCount(1);
      await expect(importButton).toBeDisabled();
      await panel(1).getByRole("radio", { name: `${run} there already` }).check();
      await expect(importButton).toBeEnabled();

      await mark(2);
      await expect(
        panel(2).getByRole("radio", { name: `${run} there already` }),
      ).toBeDisabled();
      await panel(2).getByRole("button", { name: "Create a new transaction instead" }).click();
      await importButton.click();
      await expect(
        dialog.getByText("3 transactions imported, 2 as transfers"),
      ).toBeVisible();

      const there = await api<Tx[]>(page, "GET", `/transactions?account_id=${other.id}`);
      expect(there.map((t) => Number(t.amount)).sort()).toEqual(
        [Number(amounts[0]), Number(amounts[1])].sort(),
      );
      for (const t of there) expect(t.transfer_info?.linked_account_name).toBe(account.name);
      imported = await api<Tx[]>(
        page,
        "GET",
        `/transactions?account_id=${account.id}&search=${encodeURIComponent(run)}`,
      );
      const linked = (title: string) =>
        imported.find((t) => t.title === title)?.transfer_info?.linked_account_name;
      expect(titles.map(linked)).toEqual([`${run} pot`, `${run} pot`, undefined]);
      expectNoConsoleErrors(errors);
    } finally {
      for (const t of imported) await tryApi(page, "DELETE", `/transactions/${t.id}`);
      await tryApi(page, "DELETE", `/accounts/${other.id}`);
    }
  });
}
