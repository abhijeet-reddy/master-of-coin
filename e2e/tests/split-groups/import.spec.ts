import { test, expect } from "../../fixtures/test-fixtures";
import type { Page } from "@playwright/test";
import { api, tryApi } from "../../helpers/api";
import { collectConsoleErrors, expectNoConsoleErrors } from "../../helpers/assertions";
import { createPerson, tag } from "../../helpers/transactions";

/** Importing a Splitwise group, and how a linked group differs from it (#326). Splitwise is stubbed. */

const PROVIDER = "00000000-0000-4000-8000-000000000001";

const member = (id: string, full_name: string, people: object[] = []) => ({
  external_user_id: id,
  full_name,
  is_you: id === "1",
  people,
});

async function stubSplitwise(page: Page, groups: object[]) {
  await page.route("**/api/v1/integrations/providers", (r) =>
    r.fulfill({ json: [{ id: PROVIDER, provider_type: "splitwise", is_active: true }] }),
  );
  await page.route(`**/api/v1/integrations/providers/${PROVIDER}/groups`, (r) =>
    r.fulfill({ json: groups }),
  );
}

for (const width of [320, 1280]) {
  test(`a Splitwise group is imported with who is who at ${width}px`, async ({
    authenticatedPage: page,
  }) => {
    const errors = collectConsoleErrors(page);
    const name = tag("Bran ");
    const bran = await createPerson(page, name);
    await page.setViewportSize({ width, height: 700 });
    const long = "Maximiliana Featherstonehaugh-Cholmondeley";
    await stubSplitwise(page, [
      {
        external_group_id: "77",
        name: "Goa",
        members: [member("1", "Me"), member("2", name), member("3", long), member("4", "Hodor X")],
        split_groups: [],
      },
    ]);
    let sent: unknown;
    await page.route("**/api/v1/split-groups/import", (r) => {
      sent = r.request().postDataJSON();
      return r.fulfill({ status: 201, json: { id: "g", name: "Goa", members: [], split_ways: 3 } });
    });

    await page.goto("/split-groups");
    await page.getByRole("button", { name: "Import group" }).first().click();
    const d = page.getByRole("dialog", { name: "Import a group" });
    await d.getByRole("combobox", { name: "Splitwise group" }).click();
    await page.getByRole("option", { name: /^Goa/ }).click();

    await expect(d.getByRole("combobox", { name: `${name} is` })).toHaveText(name);
    await expect(d.getByText(`Check that ${name} is the same person.`)).toBeVisible();
    const row = d.getByRole("listitem").filter({ hasText: long });
    const right = async () => {
      const dialog = (await d.boundingBox())!;
      const picker = (await row.getByRole("combobox").boundingBox())!;
      return dialog.x + dialog.width - (picker.x + picker.width);
    };
    await expect.poll(right, "px between the picker and the dialog's edge").toBeGreaterThan(8);

    await d.getByRole("combobox", { name: "Hodor X is" }).click();
    await page.getByRole("option", { name: "Leave out" }).click();
    await expect(d.getByText("3 ways")).toBeVisible();
    await d.getByRole("button", { name: "Import group" }).click();
    await expect(d).toBeHidden();
    expect(sent).toEqual({
      split_provider_id: PROVIDER,
      external_group_id: "77",
      name: "Goa",
      members: [
        { external_user_id: "2", action: "link", person_id: bran.id },
        { external_user_id: "3", action: "create", name: long },
        { external_user_id: "4", action: "leave_out" },
      ],
    });
    expectNoConsoleErrors(errors);
    await tryApi(page, "DELETE", `/people/${bran.id}`);
  });
}

test("a linked group says how it differs from its Splitwise group", async ({
  authenticatedPage: page,
}) => {
  const person = await createPerson(page, tag("E2E drift "));
  const name = tag("Drift ");
  const group = await api<object>(page, "POST", "/split-groups", { name, person_ids: [person.id] });
  await stubSplitwise(page, [
    {
      external_group_id: "77",
      name: "Goa",
      members: [member("1", "Me"), member("2", "Sansa Stark")],
      split_groups: [],
    },
  ]);
  await page.route("**/api/v1/split-groups", (r) =>
    r.fulfill({
      json: [
        {
          ...group,
          members: [
            { person_id: person.id, person_name: person.name, has_provider_mapping: true },
          ],
          config: {
            split_provider_id: PROVIDER,
            provider_type: "splitwise",
            external_group_id: "77",
          },
        },
      ],
    }),
  );

  await page.goto("/split-groups");
  const row = page.getByRole("listitem", { name });
  await expect(row).toContainText("Called “Goa” on Splitwise");
  await expect(row).toContainText(`Not in the Splitwise group: ${person.name}`);
  await expect(row).toContainText("Only in the Splitwise group: Sansa Stark");
  await expect(row).toContainText("Will not sync");

  await tryApi(page, "DELETE", `/split-groups/${(group as { id: string }).id}`);
  await tryApi(page, "DELETE", `/people/${person.id}`);
});
