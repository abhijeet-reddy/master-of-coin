import type { Page } from "@playwright/test";
import { test, expect } from "../../fixtures/test-fixtures";
import {
  collectConsoleErrors,
  expectNoConsoleErrors,
} from "../../helpers/assertions";
import { spendingAccounts } from "../../helpers/transactions";

/**
 * A bank import runs as a background job (#57). The bank sync and the job are stubbed, because
 * e2e has no bank; `job` is what the server says about the import at that moment.
 */

const SYNC = "11111111-1111-4111-8111-111111111111";
const IMPORT = "22222222-2222-4222-8222-222222222222";
const TITLES = ["Bakery", "Cinema", "Netflix"];
const NOW = new Date().toISOString();

async function stub(page: Page, pending: string[] = []) {
  const [account] = await spendingAccounts(page);
  const report = {
    provider_type: "TRUELAYER",
    account_name: "Everyday",
    bank_provider_id: "33333333-3333-4333-8333-333333333333",
    account_id: account.id,
    balance: null,
    transactions: TITLES.map((title, i) => ({
      external_id: `tx-${i}`,
      description: title,
      amount: "-5.00",
      currency: "EUR",
      date: NOW,
      transaction_type: "DEBIT",
      merchant_name: null,
      category: null,
      already_imported: false,
      pending: pending.includes(title),
    })),
    summary: {
      total_fetched: 3,
      already_imported: 0,
      new_transactions: 3 - pending.length,
      pending: pending.length,
    },
    pending_status: "AVAILABLE",
  };
  const base = { created_at: NOW, started_at: NOW, previous_job_id: null };
  const server = {
    job: { status: "PENDING" } as Record<string, unknown>,
    /** The import with these outcomes so far. */
    result(statuses: string[]) {
      const n = (s: string) => statuses.filter((x) => x === s).length;
      return {
        summary: {
          total: 3,
          processed: statuses.length,
          created: n("created"),
          transfers: 0,
          linked: 0,
          skipped: n("skipped"),
          failed: n("failed"),
        },
        items: statuses.map((status, i) => ({
          external_transaction_id: `tx-${i}`,
          status,
          title: TITLES[i],
          amount: "-5.00",
          date: NOW,
          ...(status === "failed" ? { error: "Its category is gone." } : {}),
        })),
      };
    },
  };
  await page.route(`**/jobs/${SYNC}`, (r) =>
    r.fulfill({
      json: {
        ...base,
        id: SYNC,
        job_type: "BANK_SYNC",
        status: "COMPLETED",
        completed_at: NOW,
        input: {},
        result: report,
      },
    }),
  );
  await page.route(`**/bank-providers/sync/${SYNC}`, (r) =>
    r.fulfill({
      json: { ...base, job_id: SYNC, status: "COMPLETED", result: report },
    }),
  );
  await page.route(`**/bank-providers/sync/${SYNC}/matches`, (r) =>
    r.fulfill({ json: { matches: [] } }),
  );
  await page.route(`**/bank-providers/sync/${SYNC}/imports`, (r) =>
    r.fulfill({
      status: 202,
      json: { job_id: IMPORT, status: "PENDING", total_items: 3 },
    }),
  );
  await page.route(`**/jobs/${IMPORT}`, (r) => {
    // The page itself has the same path ending; only answer the API call.
    if (r.request().resourceType() === "document") return r.fallback();
    const summary = (server.job.result as { summary: unknown } | undefined)
      ?.summary;
    return r.fulfill({
      json: {
        ...base,
        id: IMPORT,
        job_type: "BANK_IMPORT",
        input: { account_id: account.id, sync_job_id: SYNC },
        summary,
        ...server.job,
      },
    });
  });
  return server;
}

async function startImport(page: Page) {
  await page.goto(`/jobs/bank-sync/${SYNC}`);
  await page.getByRole("button", { name: "Review and import 3" }).click();
  const dialog = page.getByRole("dialog", { name: "Import bank transactions" });
  await dialog.getByRole("button", { name: "Import 3 rows" }).click();
  await expect(dialog.getByText("Waiting to start")).toBeVisible();
  return dialog;
}

test.describe("Bank import job", () => {
  test("shows the progress and then the outcome", async ({
    authenticatedPage: page,
  }) => {
    const errors = collectConsoleErrors(page);
    const server = await stub(page);
    const dialog = await startImport(page);

    // The button that was pressed is gone; the keyboard must not be left behind the dialog.
    await expect
      .poll(() =>
        page.evaluate(() => !!document.activeElement?.closest("[role=dialog]")),
      )
      .toBe(true);

    server.job = { status: "RUNNING", result: server.result(["created"]) };
    await expect(dialog.getByText("1 of 3 rows")).toBeVisible();
    await expect(
      dialog.getByRole("progressbar", { name: "Import progress" }),
    ).toHaveAttribute("aria-valuenow", "1");

    server.job = {
      status: "COMPLETED",
      completed_at: NOW,
      result: server.result(["created", "created", "created"]),
    };
    await expect(dialog.getByText("3 transactions imported.")).toBeVisible();
    expectNoConsoleErrors(errors);
  });

  test("goes on after the dialog is closed and reports on another page", async ({
    authenticatedPage: page,
  }) => {
    const server = await stub(page);
    const dialog = await startImport(page);
    await dialog.getByRole("button", { name: "Close" }).last().click();
    await expect(dialog).toHaveCount(0);
    await page.getByRole("link", { name: "Jobs", exact: true }).first().click();
    await expect(page).toHaveURL(/\/jobs$/);

    server.job = {
      status: "COMPLETED",
      completed_at: NOW,
      result: server.result(["created", "skipped", "failed"]),
    };
    const toast = page.locator("li", {
      hasText: "Some rows were not imported",
    });
    await expect(toast).toContainText("1 imported, 1 skipped, 1 failed.");
    await toast.getByRole("button", { name: "Open job" }).click();
    await expect(page).toHaveURL(new RegExp(`/jobs/bank-import/${IMPORT}$`));

    const rows = page
      .getByRole("list", { name: "Imported rows" })
      .getByRole("listitem");
    await expect(rows).toHaveCount(3);
    await expect(rows.first()).toContainText("Netflix");
    await expect(rows.first()).toContainText("Its category is gone.");
    await expect(page.getByRole("button", { name: "Retry" })).toBeVisible();
  });

  test("a pending payment is only imported when it is ticked (#368)", async ({
    authenticatedPage: page,
  }) => {
    const errors = collectConsoleErrors(page);
    await stub(page, ["Cinema"]);
    await page.goto(`/jobs/bank-sync/${SYNC}`);
    const listed = page
      .getByRole("list", { name: "Bank transactions" })
      .getByRole("listitem")
      .filter({ hasText: "Cinema" });
    await expect(listed.getByText("Pending", { exact: true })).toBeVisible();

    await page.getByRole("button", { name: "Review and import 3" }).click();
    const dialog = page.getByRole("dialog", {
      name: "Import bank transactions",
    });
    await expect(dialog.getByText("2 new, 1 pending from")).toBeVisible();
    const cinema = dialog.getByRole("checkbox", { name: "Import row 2" });
    await expect(cinema).not.toBeChecked();
    await expect(
      dialog.getByRole("checkbox", { name: "Import row 1" }),
    ).toBeChecked();
    await expect(
      dialog.getByRole("button", { name: "Import 2 rows" }),
    ).toBeVisible();

    await cinema.click();
    const sent = page.waitForRequest((r) => r.url().endsWith("/imports"));
    await dialog.getByRole("button", { name: "Import 3 rows" }).click();
    const { transactions } = (await sent).postDataJSON() as {
      transactions: Record<string, unknown>[];
    };
    // Sent like any other row.
    expect(Object.keys(transactions[1])).toEqual(Object.keys(transactions[0]));
    expect(transactions[1].external_transaction_id).toBe("tx-1");
    expectNoConsoleErrors(errors);
  });

  test("keeps the three steps inside the dialog on a small phone", async ({
    authenticatedPage: page,
  }) => {
    await page.setViewportSize({ width: 320, height: 700 });
    await stub(page);
    const dialog = await startImport(page);
    const steps = dialog.getByRole("list", { name: "Import steps" });
    await expect(async () => {
      const box = (await steps.boundingBox())!;
      const last = (await steps.getByRole("listitem").last().boundingBox())!;
      expect(last.x + last.width).toBeLessThanOrEqual(box.x + box.width + 0.5);
    }).toPass({ timeout: 5000 });
  });
});
