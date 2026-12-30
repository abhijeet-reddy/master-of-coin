import { test, expect } from "../../fixtures/test-fixtures";
import { api, tryApi } from "../../helpers/api";
import { collectConsoleErrors, expectNoConsoleErrors } from "../../helpers/assertions";
import { createPerson, tag } from "../../helpers/transactions";

/** An empty member row stays when another row is added or removed (#292). */
test("adding and removing members leaves the other rows alone", async ({
  authenticatedPage: page,
}) => {
  const errors = collectConsoleErrors(page);
  const ann = await createPerson(page, tag("E2E rows Ann "));
  const bob = await createPerson(page, tag("E2E rows Bob "));
  const name = tag("E2E rows ");

  await page.goto("/split-groups");
  await page.getByRole("button", { name: "Add group" }).first().click();
  const d = page.getByRole("dialog", { name: "Add group" });
  const rows = d.getByRole("combobox");
  const add = d.getByRole("button", { name: "Add member" });
  const pick = async (n: number, person: string) => {
    await d.getByRole("combobox", { name: `Member ${n}` }).click();
    await page.getByRole("option", { name: person }).click();
  };
  await d.getByLabel("Name").fill(name);

  // By keyboard: focus stays on the button, so each press adds a row.
  await add.focus();
  await page.keyboard.press("Enter");
  await page.keyboard.press("Enter");
  await expect(rows).toHaveText(["Pick a person", "Pick a person"]);

  await pick(1, ann.name);
  await d.getByRole("button", { name: "Remove member 1" }).click();
  await expect(rows).toHaveText(["Pick a person"]);

  await add.click();
  await pick(2, bob.name);
  await expect(rows).toHaveText(["Pick a person", bob.name]);
  await d.getByRole("button", { name: "Remove member 1" }).click();
  await expect(rows).toHaveText([bob.name]);

  const created = page.waitForResponse(
    (r) => r.request().method() === "POST" && r.url().endsWith("/split-groups"),
  );
  await d.getByRole("button", { name: "Add group" }).click();
  const res = await created;
  expect(res.request().postDataJSON()).toEqual({ name, person_ids: [bob.id] });
  await expect(d).toBeHidden();
  const group = await res.json();
  const saved = await api<{ members: { person_id: string }[] }>(
    page,
    "GET",
    `/split-groups/${group.id}`,
  );
  expect(saved.members.map((m) => m.person_id)).toEqual([bob.id]);
  expectNoConsoleErrors(errors);

  await tryApi(page, "DELETE", `/split-groups/${group.id}`);
  for (const p of [ann, bob]) await tryApi(page, "DELETE", `/people/${p.id}`);
});
