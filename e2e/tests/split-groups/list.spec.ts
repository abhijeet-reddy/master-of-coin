import { test, expect } from "../../fixtures/test-fixtures";
import type { Locator } from "@playwright/test";
import { api, tryApi } from "../../helpers/api";
import { collectConsoleErrors, expectNoConsoleErrors } from "../../helpers/assertions";
import { createPerson, tag } from "../../helpers/transactions";

/** The Split groups list: rows are spaced and divided, at phone and desktop widths (#166). */

const style = (l: Locator, property: string) =>
  l.evaluate((e, p) => parseFloat(getComputedStyle(e).getPropertyValue(p)), property);

test.describe("Split groups list", () => {
  for (const width of [360, 1280]) {
    test(`rows are padded and divided at ${width}px`, async ({ authenticatedPage: page }) => {
      const errors = collectConsoleErrors(page);
      await page.setViewportSize({ width, height: 800 });
      const person = await createPerson(page, tag("E2E group "));
      const prefix = tag("Rows");
      // The second name is one long word: it must break, not run under the badge.
      const names = [`${prefix} A`, `${prefix}${"b".repeat(50)}`];
      const ids: string[] = [];
      for (const name of names) {
        const g = await api<{ id: string }>(page, "POST", "/split-groups", {
          name,
          person_ids: [person.id],
        });
        ids.push(g.id);
      }

      await page.goto(`/split-groups?q=${encodeURIComponent(prefix)}`);
      const rows = page.getByRole("main").getByRole("listitem");
      await expect(rows).toHaveCount(2);

      for (const side of ["padding-top", "padding-bottom", "padding-left", "padding-right"]) {
        expect(await style(rows.first(), side), side).toBeGreaterThanOrEqual(12);
      }
      expect(await style(rows.first(), "border-bottom-width")).toBe(1);
      expect(await style(rows.last(), "border-bottom-width")).toBe(0);

      const name = rows.filter({ hasText: names[1] }).getByText(names[1], { exact: true });
      const cut = await name.evaluate((e) => e.scrollWidth - e.parentElement!.clientWidth);
      expect(cut, "px of the long name past its column").toBeLessThanOrEqual(0);
      expectNoConsoleErrors(errors);

      for (const id of ids) await tryApi(page, "DELETE", `/split-groups/${id}`);
      await tryApi(page, "DELETE", `/people/${person.id}`);
    });
  }
});
