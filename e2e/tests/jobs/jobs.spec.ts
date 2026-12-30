import { test, expect } from "../../fixtures/test-fixtures";
import {
  collectConsoleErrors,
  expectNoConsoleErrors,
} from "../../helpers/assertions";
import {
  createSchedule,
  openJobs,
  removeSchedule,
} from "../../helpers/schedules";
import { api } from "../../helpers/api";
import { tag } from "../../helpers/transactions";

/**
 * Jobs (UI v2): the history list, the type filter in the URL, and the detail
 * page for a job started from a schedule.
 */

test.describe("Jobs", () => {
  test("lists job history with the type filter in the URL", async ({
    authenticatedPage: page,
  }) => {
    const errors = collectConsoleErrors(page);
    await openJobs(page);
    await expect(
      page.getByRole("combobox", { name: "Job type" }),
    ).toBeVisible();

    await page.getByRole("combobox", { name: "Job type" }).click();
    await page.getByRole("option", { name: "Drift Detection" }).click();
    await expect(page).toHaveURL(/type=drift-detection/);

    // Only drift checks remain once the filtered page has loaded (or none at all).
    const list = page.getByRole("list", { name: "Job history" });
    await expect(
      list.getByRole("link", {
        name: /^(Bulk Sync|Portfolio Sync|Bank Sync)$/,
      }),
    ).toHaveCount(0);

    await page.goBack();
    await expect(page).not.toHaveURL(/type=/);
    expectNoConsoleErrors(errors);
  });

  test("shows a job's timing and input, linked to its schedule", async ({
    authenticatedPage: page,
  }) => {
    const s = await createSchedule(page, tag("E2E job detail "));
    const { job_id } = await api<{ job_id: string }>(
      page,
      "POST",
      `/schedules/${s.id}/run`,
    );

    await page.goto(`/jobs/drift-detection/${job_id}`);
    await expect(
      page.getByRole("heading", { level: 1, name: "Drift Detection" }),
    ).toBeVisible();
    const timing = page.getByLabel("Job timing");
    for (const stat of ["Created", "Started", "Completed"]) {
      await expect(timing.getByText(stat, { exact: true })).toBeVisible();
    }
    // A scheduled drift run records the resolved window, not lookback_days.
    const input = page.getByRole("region", { name: "Input" });
    for (const key of ["From", "To"]) {
      await expect(input.getByText(key, { exact: true })).toBeVisible();
    }
    await expect(page.getByRole("link", { name: /Scheduled/ })).toHaveAttribute(
      "href",
      `/schedules/${s.id}`,
    );

    await page.getByRole("link", { name: "Jobs", exact: true }).first().click();
    await expect(page).toHaveURL(/\/jobs$/);
    await expect(page.getByRole("list", { name: "Job history" })).toBeVisible();
    await removeSchedule(page, s.id);
  });

  test("opens the failed sync from the status strip alert", async ({
    authenticatedPage: page,
  }) => {
    // Stubbed: e2e has no bank whose sync could fail.
    const at = new Date().toISOString();
    const job = {
      id: "44444444-4444-4444-8444-444444444444",
      job_type: "BANK_SYNC",
      status: "FAILED",
      created_at: at,
      started_at: at,
      completed_at: at,
      error: "The bank did not answer",
    };
    await page.route(/\/api\/v1\/jobs\?/, (r) => r.fulfill({ json: [job] }));
    await page.route(`**/api/v1/jobs/${job.id}`, (r) =>
      r.fulfill({ json: job }),
    );

    await page.goto("/accounts");
    await page
      .getByRole("region", { name: "Status" })
      .getByRole("link", { name: "Last sync failed: Bank sync" })
      .click();
    await expect(page).toHaveURL(new RegExp(`/jobs/bank-sync/${job.id}$`));
    await expect(
      page.getByRole("heading", { level: 1, name: "Bank Sync" }),
    ).toBeVisible();
    await expect(page.getByText(job.error).first()).toBeVisible();
    await expect(page.getByText("Unknown job type")).toHaveCount(0);
  });

  test("rows fit the list at every width, with a whole name and summary", async ({
    authenticatedPage: page,
  }) => {
    // Stubbed: e2e has no bank to import from.
    const job = {
      id: "55555555-5555-4555-8555-555555555555",
      job_type: "BANK_IMPORT",
      status: "COMPLETED",
      created_at: "2026-12-20T12:34:56Z",
      started_at: "2026-12-20T12:34:56Z",
      completed_at: "2026-12-20T12:47:30Z",
      summary: { created: 118 },
    };
    await page.route(/\/api\/v1\/jobs\?/, (r) => r.fulfill({ json: [job] }));
    await openJobs(page);
    const list = page.getByRole("list", { name: "Job history" });
    const row = list.getByRole("listitem", { name: /^Bank Import/ });

    // 761 to 820px with the sidebar open is where the id ran under the date (#305).
    for (const width of [320, 390, 760, 761, 768, 820, 900, 1012, 1024, 1280]) {
      await page.setViewportSize({ width, height: 900 });
      // Rows slide in, so measure until they have settled.
      await expect(async () => {
        const listBox = (await list.boundingBox())!;
        const id = (await row.getByText("#55555555").boundingBox())!;
        const when = (await row.getByTitle(/2026/).boundingBox())!;
        const apart =
          id.x + id.width <= when.x ||
          when.x + when.width <= id.x ||
          id.y + id.height <= when.y ||
          when.y + when.height <= id.y;
        expect(apart, `id clear of the date at ${width}px`).toBe(true);

        for (const text of ["Bank Import", "118 imported"]) {
          const cell = row.getByText(text, { exact: true });
          const box = (await cell.boundingBox())!;
          expect(
            await cell.evaluate((el) => el.scrollWidth - el.clientWidth),
            `${text} cut at ${width}px`,
          ).toBeLessThanOrEqual(0);
          expect(
            box.x + box.width,
            `${text} inside the list at ${width}px`,
          ).toBeLessThanOrEqual(listBox.x + listBox.width);
        }
      }).toPass({ timeout: 5000 });
    }
  });

  test("shows not found for an unknown job", async ({
    authenticatedPage: page,
  }) => {
    await page.goto(
      "/jobs/drift-detection/00000000-0000-0000-0000-000000000000",
    );
    await expect(page.getByText(/not found/i).first()).toBeVisible();
  });
});
