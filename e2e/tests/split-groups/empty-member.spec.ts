import { test, expect } from "../../fixtures/test-fixtures";
import { api, tryApi } from "../../helpers/api";
import { collectConsoleErrors, expectNoConsoleErrors } from "../../helpers/assertions";
import { createPerson, tag } from "../../helpers/transactions";

/** A member row left empty says "Pick a person", in view, and is marked invalid (#288). */

const SCREENS = [
  { name: "desktop", width: 1280, height: 900 },
  { name: "short laptop", width: 1280, height: 600 },
  { name: "small phone", width: 320, height: 568 },
];

for (const { name, width, height } of SCREENS) {
  test(`an empty member row names the problem on a ${name}`, async ({
    authenticatedPage: page,
  }) => {
    const errors = collectConsoleErrors(page);
    await page.setViewportSize({ width, height });
    const members = [];
    for (let i = 0; i < 6; i++) members.push(await createPerson(page, tag(`E2E member ${i} `)));
    const added = await createPerson(page, tag("E2E added "));
    const group = await api<{ id: string; name: string }>(page, "POST", "/split-groups", {
      name: tag("E2E empty row "),
      person_ids: members.map((m) => m.id),
    });
    let writes = 0;
    page.on("request", (r) => {
      if (r.method() === "PUT" && r.url().includes("/split-groups/")) writes += 1;
    });

    await page.goto(`/split-groups?q=${encodeURIComponent(group.name)}`);
    await page.getByRole("button", { name: `Actions for ${group.name}` }).click();
    await page.getByRole("menuitem", { name: "Edit" }).click();
    const d = page.getByRole("dialog", { name: "Edit group" });
    await d.getByRole("button", { name: "Add member" }).click();

    const row = d.getByRole("combobox", { name: "Member 7" });
    const save = d.getByRole("button", { name: "Save changes" });
    const alert = d.getByRole("alert");
    // Twice, going back to the top in between: it shows each time.
    for (let attempt = 0; attempt < 2; attempt++) {
      await d.getByLabel("Name").scrollIntoViewIfNeeded();
      await save.click();
      await expect(alert).toHaveText("Pick a person");
      await expect(alert).toBeInViewport({ ratio: 1 });
      await expect(row).toBeFocused();
      await expect(row).toHaveAttribute("aria-invalid", "true");
      await expect(row).toHaveAccessibleDescription("Pick a person");
      const [r, a, s] = [
        (await row.boundingBox())!,
        (await alert.boundingBox())!,
        (await save.boundingBox())!,
      ];
      // Under its picker, and above the dialog's footer.
      expect(a.y).toBeGreaterThanOrEqual(r.y + r.height);
      expect(a.y + a.height).toBeLessThanOrEqual(s.y);
    }
    expect(writes, "saves sent with an empty row").toBe(0);

    await row.click();
    await page.getByRole("option", { name: added.name }).click();
    await expect(alert).toHaveCount(0);
    await save.click();
    await expect(d).toBeHidden();
    const saved = await api<{ members: { person_id: string }[] }>(
      page,
      "GET",
      `/split-groups/${group.id}`,
    );
    expect(saved.members.map((m) => m.person_id)).toContain(added.id);
    expectNoConsoleErrors(errors);

    await tryApi(page, "DELETE", `/split-groups/${group.id}`);
    for (const p of [...members, added]) await tryApi(page, "DELETE", `/people/${p.id}`);
  });
}
