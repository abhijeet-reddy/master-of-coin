import { test, expect } from "../../fixtures/test-fixtures";
import { api, tryApi } from "../../helpers/api";
import { collectConsoleErrors, expectNoConsoleErrors } from "../../helpers/assertions";
import { createPerson, tag } from "../../helpers/transactions";

/** "Create on Splitwise" says why it can't run, and is still reached by keyboard (#125). */
for (const width of [320, 1280]) {
  test(`a group with an unlinked member says who to link at ${width}px`, async ({
    authenticatedPage: page,
  }) => {
    const errors = collectConsoleErrors(page);
    await page.setViewportSize({ width, height: 700 });
    // Long enough to take several lines.
    const person = await createPerson(page, tag("Maximiliana Featherstonehaugh-Cholmondeley "));
    const name = tag("E2E create ");
    const group = await api<{ id: string }>(page, "POST", "/split-groups", {
      name,
      person_ids: [person.id],
    });
    await page.route("**/api/v1/integrations/providers", (r) =>
      r.fulfill({
        json: [
          {
            id: "00000000-0000-4000-8000-000000000001",
            provider_type: "splitwise",
            is_active: true,
          },
        ],
      }),
    );
    const creates: string[] = [];
    page.on("request", (r) => r.url().endsWith("/provider-group") && creates.push(r.url()));

    await page.goto(`/split-groups?q=${encodeURIComponent(name)}`);
    await page.getByRole("button", { name: `Actions for ${name}` }).focus();
    await page.keyboard.press("Enter");
    await page.keyboard.press("ArrowDown");
    const create = page.getByRole("menuitem", { name: /Create on Splitwise/ });
    await expect(create).toBeFocused();
    await expect(create).toHaveAttribute("aria-disabled", "true");
    await expect(create).toContainText(`Link to Splitwise first: ${person.name}`);

    // The reason keeps clear of the next item, and the menu inside the window.
    const next = page.getByRole("menuitem", { name: "Link to a provider group" });
    const reason = create.getByText(/Link to Splitwise first/).last();
    await expect(async () => {
      const text = (await reason.boundingBox())!;
      expect(text.y + text.height).toBeLessThanOrEqual((await next.boundingBox())!.y);
      const menu = (await page.getByRole("menu").boundingBox())!;
      expect(menu.x).toBeGreaterThan(0);
      expect(menu.x + menu.width).toBeLessThan(width);
    }).toPass();

    await page.keyboard.press("Enter");
    await expect(create).toBeVisible();
    expect(creates).toEqual([]);
    expectNoConsoleErrors(errors);

    await tryApi(page, "DELETE", `/split-groups/${group.id}`);
    await tryApi(page, "DELETE", `/people/${person.id}`);
  });
}
