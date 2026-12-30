import type { Page } from "@playwright/test";
import { test, expect } from "../../fixtures/test-fixtures";
import {
  collectConsoleErrors,
  expectNoConsoleErrors,
} from "../../helpers/assertions";

/**
 * Ignoring items of a drift report (#41). The finished check is stubbed, because e2e has no
 * split provider; the stub answers an ignore the way the server does.
 */

const JOB = "66666666-6666-4666-8666-666666666666";
const NOW = "2026-12-20T12:34:56Z";
const MISSING = ["Concert", "Boat hire", "Coffee"];

async function stub(page: Page) {
  const report = {
    summary: {
      total_local: 1,
      total_external: 4,
      synced: 0,
      drifted: 1,
      missing_on_external: 0,
      missing_on_local: 3,
      ignored: 0,
    },
    drifted: [
      {
        transaction_id: "t1",
        transaction_title: "Dinner",
        transaction_date: NOW,
        local_amount: "-101.00",
        external_expense_id: "501",
        external_description: "Dinner",
        external_cost: "120.0",
        external_date: NOW,
        local_splits: [
          {
            person_name: "Arya Stark",
            external_user_id: "2",
            owed_share: "50.50",
            paid_share: "0.00",
          },
        ],
        own_share: {
          external_user_id: "1",
          owed_share: "50.50",
          paid_share: "101.00",
        },
        external_splits: [
          {
            external_user_id: "1",
            first_name: "Local",
            last_name: "Payer",
            owed_share: "60.0",
            paid_share: "120.0",
          },
          {
            external_user_id: "2",
            first_name: "Arya",
            last_name: "Stark",
            owed_share: "60",
            paid_share: "0",
          },
        ],
        provider_type: "splitwise",
        ignored: false,
      },
    ],
    missing_on_external: [],
    missing_on_local: MISSING.map((description, i) => ({
      external_expense_id: `90${i}`,
      description,
      cost: "30.0",
      currency_code: "EUR",
      date: NOW,
      users: [],
      provider_type: "splitwise",
      ignored: false,
    })),
  };
  const base = {
    status: "COMPLETED",
    created_at: NOW,
    started_at: NOW,
    completed_at: NOW,
  };
  await page.route(`**/api/v1/jobs/${JOB}`, (r) =>
    r.fulfill({
      json: {
        ...base,
        id: JOB,
        job_type: "DRIFT_DETECTION",
        previous_job_id: null,
        schedule_id: null,
        input: {},
        summary: report.summary,
        result: report,
      },
    }),
  );
  await page.route(`**/api/v1/drift-detection/${JOB}`, (r) =>
    r.fulfill({ json: { ...base, job_id: JOB, result: report } }),
  );
  await page.route(`**/api/v1/drift-detection/${JOB}/ignored`, (r) => {
    const { ignored, items } = r.request().postDataJSON() as {
      ignored: boolean;
      items: { transaction_id?: string; external_expense_id?: string }[];
    };
    for (const item of items) {
      for (const d of report.drifted)
        if (d.transaction_id === item.transaction_id) d.ignored = ignored;
      for (const m of report.missing_on_local)
        if (m.external_expense_id === item.external_expense_id)
          m.ignored = ignored;
    }
    const open = (rows: { ignored: boolean }[]) =>
      rows.filter((i) => !i.ignored).length;
    report.summary.drifted = open(report.drifted);
    report.summary.missing_on_local = open(report.missing_on_local);
    report.summary.ignored =
      4 - report.summary.drifted - report.summary.missing_on_local;
    return r.fulfill({ json: { ...base, job_id: JOB, result: report } });
  });
}

test.describe("Ignoring drift items", () => {
  test("shows the user's own share as You on both sides (#331)", async ({
    authenticatedPage: page,
  }) => {
    await stub(page);
    await page.goto(`/jobs/drift-detection/${JOB}`);
    const panel = page.getByRole("region", { name: "Drift report" });
    await expect(
      panel.getByText(
        "You: paid 101.00 and owe 50.50 here, paid 120.00 and owe 60.00 on Splitwise",
      ),
    ).toBeVisible();
    await expect(
      panel.getByText("Arya Stark: owes 50.50 here, owes 60.00 on Splitwise"),
    ).toBeVisible();
    await expect(panel.getByText("none here")).toHaveCount(0);
    await expect(panel.getByText("Local Payer")).toHaveCount(0);
  });

  test("ignores a group, undoes it, and keeps the sync wizard to the rest", async ({
    authenticatedPage: page,
  }) => {
    const errors = collectConsoleErrors(page);
    await stub(page);
    await page.goto(`/jobs/drift-detection/${JOB}`);
    const panel = page.getByRole("region", { name: "Drift report" });
    const tab = (name: RegExp) => panel.getByRole("tab", { name });

    await tab(/^Missing locally/).click();
    await panel.getByRole("checkbox", { name: "Select all (0/3)" }).click();
    await panel.getByRole("button", { name: "Ignore 3" }).click();
    await expect(
      panel.getByText("Nothing left here. The rest is under Ignored."),
    ).toBeVisible();
    await expect(tab(/^Ignored/)).toHaveText("Ignored3");

    await page.getByRole("button", { name: "Undo" }).click();
    await expect(tab(/^Missing locally/)).toHaveText("Missing locally3");
    await expect(tab(/^Ignored/)).toHaveText("Ignored0");

    await panel.getByRole("checkbox", { name: "Select Concert" }).click();
    await panel.getByRole("button", { name: "Ignore 1" }).click();
    await expect(tab(/^Ignored/)).toHaveText("Ignored1");

    await page.getByRole("button", { name: "Sync with provider" }).click();
    const wizard = page.getByRole("dialog");
    for (let step = 0; step < 2; step++)
      await wizard.getByRole("button", { name: /^(Next|Skip)$/ }).click();
    await expect(wizard.getByText("Boat hire")).toBeVisible();
    await expect(wizard.getByText("Concert")).toHaveCount(0);
    expectNoConsoleErrors(errors);
  });

  test("shows all four tabs and whole labels at every width", async ({
    authenticatedPage: page,
  }) => {
    await stub(page);
    await page.goto(`/jobs/drift-detection/${JOB}`);
    const panel = page.getByRole("region", { name: "Drift report" });
    await panel.getByRole("checkbox", { name: "Select Dinner" }).click();
    await panel.getByRole("button", { name: "Ignore 1" }).click();
    await expect(panel.getByLabel("Drift summary")).toContainText("Ignored");

    // At 768px the sidebar leaves the report 488px, less than on a wide phone.
    for (const width of [320, 390, 560, 760, 768, 834, 1024, 1280]) {
      await page.setViewportSize({ width, height: 900 });
      await expect(async () => {
        const box = (await panel.boundingBox())!;
        for (const tab of await panel.getByRole("tab").all()) {
          const t = (await tab.boundingBox())!;
          const name = `${await tab.textContent()} at ${width}px`;
          expect(t.x, name).toBeGreaterThanOrEqual(box.x - 0.5);
          expect(t.x + t.width, name).toBeLessThanOrEqual(
            box.x + box.width + 0.5,
          );
        }
        const cut = await panel
          .getByLabel("Drift summary")
          .locator("dt, dd")
          .evaluateAll((cells) =>
            cells
              .filter((c) => {
                const text = document.createRange();
                text.selectNodeContents(c);
                return (
                  text.getBoundingClientRect().right >
                  c.getBoundingClientRect().right + 0.5
                );
              })
              .map((c) => c.textContent),
          );
        expect(cut, `cut at ${width}px`).toEqual([]);
      }).toPass({ timeout: 5000 });
    }
  });
});
