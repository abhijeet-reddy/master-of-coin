import { test, expect } from "../../fixtures/test-fixtures";
import type { Locator, Page } from "@playwright/test";
import { api } from "../../helpers/api";
import { openReview } from "../../helpers/import";
import { createPerson, createTx, tag } from "../../helpers/transactions";

/**
 * Asking about Splitwise before a split is saved (#365). The test stack has no split
 * provider, so its answers are played by the test; the rest is the real app.
 */

const config = {
  split_provider_id: "00000000-0000-4000-8000-000000000001",
  provider_type: "splitwise",
  external_user_id: "900002",
};
const suggestion = (id: string, title: string, over: object = {}) => ({
  expense_id: id,
  title,
  date: "2026-12-23T12:00:00Z",
  cost: "49.97",
  currency: "EUR",
  expense_url: `https://secure.splitwise.com/#/expenses/${id}`,
  exact: false,
  reasons: [
    { kind: "amount", difference: "-0.03" },
    { kind: "date", days: -1 },
  ],
  people: [
    { name: "Arya", is_you: false, paid: "49.97", owed: "0.00" },
    { name: "You", is_you: true, paid: "0.00", owed: "49.97" },
  ],
  ...over,
});
const answer = (over: object = {}) => ({
  provider_type: "splitwise",
  status: "checked",
  seen: "s1",
  preselected: null,
  suggestions: [suggestion("1", "Settle up")],
  not_compared: 0,
  ...over,
});

/** A person who is on Splitwise, as far as the web app can tell. */
async function onSplitwise(page: Page) {
  const person = await createPerson(page, tag("E2E links "));
  const people = await api<{ id: string }[]>(page, "GET", "/people");
  await page.route("**/api/v1/people", (r) =>
    r.fulfill({
      json: people.map((p) => (p.id === person.id ? { ...p, split_config: config } : p)),
    }),
  );
  return person;
}

/** Open the form with money in from a person who is on Splitwise. */
async function openSplit(page: Page, title: string, found: () => object) {
  const person = await onSplitwise(page);
  await page.route("**/api/v1/split-matches", (r) =>
    r.fulfill({ json: { rows: [{ key: "form", providers: [found()], not_connected: [] }] } }),
  );
  await page.goto("/transactions");
  await page.getByRole("button", { name: "Add transaction" }).first().click();
  const form = page.getByRole("dialog", { name: "Add transaction" });
  await form.getByRole("radio", { name: "Money in" }).check();
  await form.getByRole("combobox", { name: "Account" }).click();
  await page.getByRole("option").first().click();
  await form.getByLabel("Title").fill(title);
  await form.getByLabel("Amount").fill("50");
  await form.getByRole("switch", { name: "Split with others" }).click();
  await form.getByRole("button", { name: "Add person" }).click();
  await form.getByRole("combobox", { name: /Person 1/ }).click();
  await page.getByRole("option", { name: person.name }).click();
  await form.getByLabel("Owes").fill("50");
  return form;
}

/** What each save sent. The real server gets it without the links it can't know. */
async function watchSaves(page: Page, refuse?: () => object | null) {
  const sent: unknown[] = [];
  await page.route(/\/api\/v1\/transactions$/, async (route) => {
    if (route.request().method() !== "POST") return route.continue();
    const { split_links, ...body } = route.request().postDataJSON();
    sent.push(split_links);
    const links = refuse?.();
    if (links) return route.fulfill({ status: 428, json: { error: "Changed", links: [links] } });
    return route.continue({ postData: JSON.stringify(body) });
  });
  return sent;
}

const fits = (box: Locator) =>
  expect.poll(() => box.evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(0);

for (const width of [320, 390, 768, 1280]) {
  test(`a near match has to be picked before saving at ${width}px`, async ({ page }) => {
    await page.setViewportSize({ width, height: 800 });
    const title = tag("Near");
    const form = await openSplit(page, title, () => answer());
    const sent = await watchSaves(page);
    const links = form.getByRole("group", { name: "Splitwise and SplitPro" });

    await expect(links.getByText("€0.03 less")).toBeVisible();
    await expect(links.getByText("1 day earlier")).toBeVisible();
    await expect(links.getByRole("radio", { checked: true })).toHaveCount(0);
    await fits(links);
    // The question can be below the fold, so it is said beside Save too.
    const summary = form.getByRole("button", { name: "Pick what to do on Splitwise" });
    await expect(summary).toBeInViewport({ ratio: 1 });

    const save = form.getByRole("button", { name: "Add transaction" });
    await save.click();
    const option = links.getByRole("radio", { name: /Link to Settle up/ });
    await expect(option).toBeFocused();
    await expect(links.getByText("Pick what to do on Splitwise, then save.")).toBeVisible();
    expect(sent).toEqual([]);

    await option.check();
    await expect(links).toContainText("the €0.03 difference is accepted");
    await save.click();
    await expect(form).toBeHidden();
    expect(sent).toEqual([
      [{ provider_type: "splitwise", action: "link", expense_id: "1", seen: "s1" }],
    ]);
  });
}

test("a new entry is picked when nothing is like it, and editing drops a pick", async ({
  page,
}) => {
  let asked = 0;
  const form = await openSplit(page, tag("New"), () =>
    answer({ seen: `s${++asked}`, suggestions: [], preselected: { action: "create" } }),
  );
  const sent = await watchSaves(page);
  const links = form.getByRole("group", { name: "Splitwise and SplitPro" });
  await expect(links.getByRole("radio", { name: /Create a new entry/ })).toBeChecked();
  const local = links.getByRole("radio", { name: /Keep in MOC only/ });
  await local.check();
  await expect(form.getByRole("button", { name: "Not sent to Splitwise" })).toBeVisible();

  // The pick was made for 50.00.
  await form.getByLabel("Amount").fill("60");
  await expect(local).not.toBeChecked();
  await expect(links.getByRole("radio", { name: /Create a new entry/ })).toBeChecked();
  await form.getByRole("button", { name: "Add transaction" }).click();
  await expect(form).toBeHidden();
  expect(sent).toEqual([
    [{ provider_type: "splitwise", action: "create", seen: `s${asked}` }],
  ]);
});

test("a change on Splitwise is asked about before anything is saved", async ({ page }) => {
  const form = await openSplit(page, tag("Changed"), () =>
    answer({ suggestions: [], preselected: { action: "create" } }),
  );
  let first = true;
  const sent = await watchSaves(page, () => {
    if (!first) return null;
    first = false;
    const now = [suggestion("2", "Just added", { exact: true, cost: "50.00", reasons: [] })];
    return {
      ...answer({ seen: "s2", suggestions: now, preselected: { action: "link", expense_id: "2" } }),
      title: "Changed",
      index: 0,
      why: "changed",
    };
  });
  await expect(form.getByRole("radio", { name: /Create a new entry/ })).toBeChecked();
  await form.getByRole("button", { name: "Add transaction" }).click();

  const ask = page.getByRole("dialog", { name: "Confirm outside changes" });
  await expect(ask).toContainText("Something changed on Splitwise since you looked.");
  await expect(ask.getByRole("radio", { name: /Link to Just added/ })).toBeChecked();
  await ask.getByRole("button", { name: "Save" }).click();
  await expect(form).toBeHidden();
  expect(sent).toEqual([
    [{ provider_type: "splitwise", action: "create", seen: "s1" }],
    [{ provider_type: "splitwise", action: "link", expense_id: "2", seen: "s2" }],
  ]);
});

test("Splitwise being down never blocks a save", async ({ page }) => {
  const form = await openSplit(page, tag("Down"), () =>
    answer({ status: "unreachable", seen: undefined, suggestions: [] }),
  );
  const sent = await watchSaves(page);
  await expect(form.getByText("so it wasn't checked")).toBeVisible();
  await form.getByRole("button", { name: "Add transaction" }).click();
  await expect(form).toBeHidden();
  expect(sent).toEqual([
    [{ provider_type: "splitwise", action: "review", seen: "unreachable" }],
  ]);
});

for (const width of [320, 768, 1280]) {
  test(`links to review are answered together at ${width}px`, async ({ page }) => {
    await page.setViewportSize({ width, height: 800 });
    const tx = await createTx(page, tag("Waiting"), 50);
    const link = (id: string, over: object = {}) => ({
      id,
      transaction_id: tx.id,
      title: `Groceries for the long weekend in Connemara ${id}`,
      amount: "50.00",
      currency: "EUR",
      date: "2026-12-24T12:00:00Z",
      account_name: "Current",
      is_debt: false,
      provider_type: "splitwise",
      reason: "not_asked",
      people: ["Arya"],
      ...over,
    });
    let waiting = [
      link("a"),
      link("b", { reason: "link_failed", detail: "The expense you picked was deleted there" }),
      link("c", { reason: "unreachable" }),
    ];
    await page.route("**/api/v1/split-links", (r) => r.fulfill({ json: waiting }));
    await page.route("**/api/v1/split-links/matches*", (r) =>
      r.fulfill({
        json: [
          { id: "a", ...answer() },
          { id: "b", ...answer({ suggestions: [], preselected: { action: "create" } }) },
          { id: "c", ...answer({ status: "unreachable", suggestions: [] }) },
        ],
      }),
    );
    let sent: unknown;
    await page.route("**/api/v1/split-links/resolve", (r) => {
      sent = r.request().postDataJSON();
      waiting = waiting.slice(2);
      return r.fulfill({
        json: [
          { id: "a", status: "local" },
          { id: "b", status: "synced" },
        ],
      });
    });

    await page.goto("/transactions");
    await page.getByRole("link", { name: /3 splits wait/ }).click();
    await expect(page.getByRole("heading", { level: 1, name: "Links to review" })).toBeVisible();
    const row = (id: string) =>
      page.getByRole("main").getByRole("listitem").filter({ hasText: `Connemara ${id}` });
    await expect(row("b")).toContainText("The expense you picked was deleted there");
    await expect(row("c")).toContainText("so it wasn't checked");
    await fits(page.locator("html"));
    await expect(page.getByText("1 of 3 picked")).toBeVisible();

    await row("a").getByRole("radio", { name: /Keep in MOC only/ }).check();
    await page.getByRole("button", { name: "Save 2 choices" }).click();
    await expect(row("a")).toHaveCount(0);
    await expect(row("c")).toBeVisible();
    expect(sent).toEqual({
      links: [
        { id: "a", action: "local", seen: "s1" },
        { id: "b", action: "create", seen: "s1" },
      ],
    });
  });
}

for (const width of [320, 390, 768, 1280]) {
  test(`every split of an import gets its own choice at ${width}px`, async ({ page }) => {
    await page.setViewportSize({ width, height: 800 });
    const person = await onSplitwise(page);
    const run = tag("Links ");
    const titles = ["near", "exact", "new", "plain"].map((t) => `${run} ${t}`);
    const { dialog } = await openReview(page, titles);
    const one = { exact: true, reasons: [] };
    const looks: { title: string; key: string }[][] = [];
    await page.route("**/api/v1/split-matches", (r) => {
      const { rows } = r.request().postDataJSON() as { rows: { title: string; key: string }[] };
      looks.push(rows);
      const found = (title: string) => {
        if (title.endsWith("near")) return answer();
        if (title.endsWith("exact"))
          return answer({
            suggestions: [suggestion("2", "Exactly this", one)],
            preselected: { action: "link", expense_id: "2" },
          });
        return answer({ suggestions: [], preselected: { action: "create" } });
      };
      const providers = (title: string) => [found(title)];
      return r.fulfill({
        json: {
          rows: rows.map((x) => ({ key: x.key, providers: providers(x.title), not_connected: [] })),
        },
      });
    });
    let sent: { title: string; split_links?: unknown }[] = [];
    await page.route("**/api/v1/transactions/bulk-create", (r) => {
      sent = r.request().postDataJSON().transactions;
      const data = { created: 4, transfers: 0, failed: 0, transactions: [], errors: [] };
      return r.fulfill({ json: { success: true, data } });
    });

    // Split the first three at once: that is one look-up, not three.
    await dialog.getByRole("checkbox", { name: "Import row 4" }).uncheck();
    await dialog.getByRole("combobox", { name: "Split selected rows with" }).click();
    await page.getByRole("option", { name: person.name }).click();
    await page.keyboard.press("Escape");
    await dialog.getByRole("button", { name: "Split equally" }).click();
    await dialog.getByRole("checkbox", { name: "Import row 4" }).check();

    await expect(dialog.getByText("1 split needs a choice on Splitwise.")).toBeVisible();
    await expect(dialog.getByText("1 linked, 1 new.")).toBeVisible();
    expect(looks.map((rows) => rows.length)).toEqual([3]);
    const importAll = dialog.getByRole("button", { name: "Import 4 rows" });
    await expect(importAll).toBeDisabled();
    await expect(dialog.getByText("Pick what to do with each split, then import.")).toBeVisible();
    // What was picked for the user is one line; what is open is not.
    await expect(dialog.getByText("Links to Exactly this on Splitwise.")).toBeVisible();
    await expect(dialog.getByRole("radiogroup")).toHaveCount(1);

    await dialog.getByRole("button", { name: "Go to the next one" }).click();
    const near = dialog.getByRole("radio", { name: /Link to Settle up/ });
    await expect(near).toBeFocused();
    await expect(near).toBeInViewport();
    // On the smallest phones the row and its question don't fit together.
    if (width > 320) await expect(dialog.getByLabel("Title, row 1")).toBeInViewport();
    await fits(dialog);

    await near.check();
    await expect(dialog.getByText("Every split has a choice.")).toBeVisible();
    await expect(importAll).toBeEnabled();
    await dialog.getByRole("button", { name: "Done" }).click();
    await expect(dialog.getByRole("radiogroup")).toHaveCount(0);
    const change = dialog.getByRole("button", { name: "Change what happens on Splitwise" });
    await expect(change.first()).toBeFocused();
    await change.nth(2).click();
    await dialog.getByRole("radio", { name: /Keep in MOC only/ }).check();
    await expect(dialog.getByText("2 linked, 1 MOC only.")).toBeVisible();

    await importAll.click();
    await expect(dialog.getByText("4 transactions imported.")).toBeVisible();
    const choice = (over: object) => [{ provider_type: "splitwise", ...over, seen: "s1" }];
    expect(sent.map((r) => r.split_links)).toEqual([
      choice({ action: "link", expense_id: "1" }),
      choice({ action: "link", expense_id: "2" }),
      choice({ action: "local" }),
      undefined,
    ]);
  });
}

test("an import asks again when Splitwise changed since the review", async ({ page }) => {
  const person = await onSplitwise(page);
  const run = tag("Again ");
  const { dialog } = await openReview(page, [`${run} plain`, `${run} split`]);
  await page.route("**/api/v1/split-matches", (r) => {
    const [row] = (r.request().postDataJSON() as { rows: { key: string }[] }).rows;
    const providers = [answer({ suggestions: [], preselected: { action: "create" } })];
    return r.fulfill({ json: { rows: [{ key: row.key, providers, not_connected: [] }] } });
  });
  await page.route("**/api/v1/transactions/bulk-create", (r) =>
    r.fulfill({
      status: 428,
      json: { error: "Changed", links: [{ ...answer({ seen: "s2" }), title: "x", index: 1, why: "changed" }] },
    }),
  );
  await dialog.getByRole("button", { name: "Split, row 2" }).click();
  await dialog.getByRole("combobox", { name: /Person 1/ }).click();
  await page.getByRole("option", { name: person.name }).click();
  await expect(dialog.getByText("Adds a new entry on Splitwise")).toBeVisible();

  await dialog.getByRole("button", { name: "Import 2 rows" }).click();
  await expect(dialog.getByText("Something changed on the split provider")).toBeVisible();
  await expect(dialog.getByRole("radio", { name: /Link to Settle up/ })).toBeVisible();
  await expect(dialog.getByRole("button", { name: "Import 2 rows" })).toBeDisabled();
});

for (const width of [320, 1280]) {
  test(`somebody can be connected from the split at ${width}px (#433)`, async ({ page }) => {
    await page.setViewportSize({ width, height: 800 });
    const person = await createPerson(page, tag("E2E connect "));
    const provider = { id: config.split_provider_id, provider_type: "splitwise", is_active: true };
    await page.route("**/api/v1/integrations/providers", (r) => r.fulfill({ json: [provider] }));
    await page.route("**/api/v1/integrations/providers/*/friends", (r) =>
      r.fulfill({
        json: [{ id: 900002, first_name: person.name, last_name: "", email: null }],
      }),
    );
    let connected = false;
    const people = await api<{ id: string }[]>(page, "GET", "/people");
    const mine = () => (connected ? { split_config: config } : {});
    await page.route("**/api/v1/people", (r) =>
      r.fulfill({ json: people.map((p) => (p.id === person.id ? { ...p, ...mine() } : p)) }),
    );
    await page.route("**/api/v1/people/*/split-config", (r) => {
      if (r.request().method() === "GET") return r.fulfill({ status: 404, json: { error: "None" } });
      connected = true;
      return r.fulfill({ json: { id: "c", person_id: person.id, ...config } });
    });
    await page.route("**/api/v1/split-matches", (r) =>
      r.fulfill({ json: { rows: [{ key: "form", providers: [answer()], not_connected: [] }] } }),
    );
    const sent = await watchSaves(page);

    await page.goto("/transactions");
    await page.getByRole("button", { name: "Add transaction" }).first().click();
    const form = page.getByRole("dialog", { name: "Add transaction" });
    await form.getByRole("combobox", { name: "Account" }).click();
    await page.getByRole("option").first().click();
    await form.getByLabel("Title").fill("Typed before");
    await form.getByLabel("Amount").fill("50");
    await form.getByRole("switch", { name: "Split with others" }).click();
    await form.getByRole("button", { name: "Add person" }).click();
    await form.getByRole("combobox", { name: /Person 1/ }).click();
    await page.getByRole("option", { name: person.name }).click();
    await form.getByLabel("Owes").fill("20");
    const connect = form.getByRole("button", { name: `Connect ${person.name}` });
    await fits(form);
    await connect.click();

    const link = page.getByRole("dialog", { name: "Link split provider" });
    await expect(link.getByRole("combobox", { name: "Friend" })).toContainText(person.name);
    await link.getByRole("button", { name: "Link", exact: true }).click();
    await expect(link).toBeHidden();

    // The question is there now, what was typed still is, and nothing was saved on the way.
    await expect(form.getByText("Possible match on Splitwise")).toBeVisible();
    await expect(connect).toHaveCount(0);
    await expect(form.getByLabel("Title")).toHaveValue("Typed before");
    await expect(form.getByLabel("Owes")).toHaveValue("20");
    expect(sent).toEqual([]);
  });
}
