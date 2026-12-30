import { test, expect } from "../../fixtures/test-fixtures";
import { api, tryApi } from "../../helpers/api";
import { collectConsoleErrors, expectNoConsoleErrors } from "../../helpers/assertions";
import { openReview } from "../../helpers/import";
import { tag } from "../../helpers/transactions";

/** Splitting import rows with people in the review (#367), through a real CSV import. */

interface Tx {
  id: string;
  title: string;
  splits?: { person_id: string; amount: string }[];
}

for (const [size, viewport] of [
  ["desktop", { width: 1280, height: 800 }],
  ["phone", { width: 390, height: 844 }],
] as const) {
  test(`rows are split together, changed, refused and imported (${size})`, async ({
    authenticatedPage: page,
  }) => {
    await page.setViewportSize(viewport);
    const errors = collectConsoleErrors(page);
    const run = tag("Share ");
    const person = await api<{ id: string }>(page, "POST", "/people", { name: `${run} pal` });
    let accountId = "";

    try {
      const titles = [`${run} dinner`, `${run} taxi`, `${run} plain`];
      const { dialog, account, amounts } = await openReview(page, titles);
      accountId = account.id;
      const importButton = dialog.getByRole("button", { name: "Import 3 rows" });
      const panel = (n: number) => dialog.getByRole("group", { name: `Split of row ${n}` });

      // The same person on two of the three rows.
      await dialog.getByRole("checkbox", { name: "Import row 3" }).click();
      await dialog.getByRole("combobox", { name: "Split selected rows with" }).click();
      await page.getByRole("option", { name: `${run} pal` }).click();
      await page.keyboard.press("Escape");
      await dialog.getByRole("button", { name: "Split equally" }).first().click();
      await expect(dialog.getByText(`2 rows split with ${run} pal.`)).toBeVisible();
      await dialog.getByRole("checkbox", { name: "Import row 3" }).click();

      // One of them changed by hand: too much is refused by name, then put right.
      await dialog.getByRole("button", { name: "Change the split of row 2" }).click();
      const share = panel(2).getByLabel("Owes");
      await share.fill("99999");
      await expect(
        dialog.getByText(`Row 2, ${titles[1]}: Shares cannot add up to more than the amount.`),
      ).toBeVisible();
      await expect(importButton).toBeDisabled();
      await share.fill("12.34");
      await importButton.click();
      await expect(dialog.getByText("3 transactions imported")).toBeVisible();

      const imported = await api<Tx[]>(
        page,
        "GET",
        `/transactions?account_id=${account.id}&search=${encodeURIComponent(run)}`,
      );
      const shares = titles.map((title) =>
        (imported.find((t) => t.title === title)?.splits ?? []).map((s) =>
          Math.abs(Number(s.amount)),
        ),
      );
      const half = Math.ceil(Math.round(Number(amounts[0]) * 100) / 2) / 100;
      expect(shares).toEqual([[half], [12.34], []]);
      expectNoConsoleErrors(errors);
    } finally {
      if (accountId) {
        const left = await api<Tx[]>(
          page,
          "GET",
          `/transactions?account_id=${accountId}&search=${encodeURIComponent(run)}`,
        );
        for (const t of left) await tryApi(page, "DELETE", `/transactions/${t.id}`);
      }
      await tryApi(page, "DELETE", `/people/${person.id}`);
    }
  });
}
