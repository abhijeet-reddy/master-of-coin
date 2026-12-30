import type { Locator, Page } from "@playwright/test";
import { test, expect } from "../../fixtures/test-fixtures";
import { openAccounts } from "../../helpers/accounts";
import {
  createBudget,
  openBudget,
  openBudgets,
  removeBudget,
} from "../../helpers/budgets";
import { openCategories } from "../../helpers/categories";
import { openPeople } from "../../helpers/people";
import { openSchedules } from "../../helpers/schedules";
import {
  createApiKey,
  openSettings,
  revokeApiKey,
} from "../../helpers/settings";
import { tag } from "../../helpers/transactions";

/**
 * A budget, account, person or category (#274), or an API key, schedule or
 * budget range (#280), the server refuses. As in #259 and #266, the message is
 * the last thing in the form, so in a form taller than the dialog it was added
 * below the visible part.
 */

const REFUSAL = "The server refused this save.";

const SCREENS = [
  { name: "short laptop", width: 1280, height: 600 },
  { name: "phone", width: 390, height: 844 },
  { name: "small phone", width: 320, height: 568 },
];

interface Flow {
  what: string;
  issue: string;
  /** The write to refuse. */
  url: RegExp;
  /** Open the page. Returns the clean-up for anything it had to create. */
  open: (page: Page) => Promise<void | (() => Promise<unknown>)>;
  /** The page's button, which is also the dialog's title unless `title` is set. */
  add: string | RegExp;
  title?: string;
  save: string;
  /** Fill the form up to the save. Fills the name when left out. */
  fill?: (d: Locator) => Promise<void>;
  /** The field at the top of the form when it is saved. The name when left out. */
  top?: (d: Locator) => Locator;
}

const nameOf = (d: Locator) => d.getByLabel("Name");
const fillName = (d: Locator) => nameOf(d).fill("Refused");

const FLOWS: Flow[] = [
  {
    what: "a budget",
    issue: "#274",
    url: /\/budgets$/,
    open: openBudgets,
    add: "Create budget",
    save: "Create budget",
    fill: async (d) => {
      await fillName(d);
      await d.getByLabel("Limit").fill("100");
    },
  },
  {
    what: "an account",
    issue: "#274",
    url: /\/accounts$/,
    open: openAccounts,
    add: "Add account",
    save: "Create account",
  },
  {
    what: "a person",
    issue: "#274",
    url: /\/people$/,
    open: openPeople,
    add: "Add person",
    save: "Add person",
  },
  {
    what: "a category",
    issue: "#274",
    url: /\/categories$/,
    open: openCategories,
    add: "Create category",
    save: "Create category",
  },
  {
    what: "a new API key",
    issue: "#280",
    url: /\/api-keys$/,
    open: (page) => openSettings(page, "api-keys"),
    add: "Create API key",
    save: "Create key",
    fill: async (d) => {
      await fillName(d);
      await d.getByRole("button", { name: "Next" }).click();
      await d.getByRole("checkbox", { name: "Transactions read" }).check();
    },
    top: (d) => d.getByRole("checkbox", { name: "Transactions read" }),
  },
  {
    what: "an edited API key",
    issue: "#280",
    url: /\/api-keys\/[^/]+$/,
    open: async (page) => {
      const key = await createApiKey(page, tag("E2E refused "));
      await openSettings(page, "api-keys");
      return () => revokeApiKey(page, key.id);
    },
    add: /^Edit E2E refused /,
    title: "Edit API key",
    save: "Save changes",
  },
  {
    what: "a schedule",
    issue: "#280",
    url: /\/schedules$/,
    open: openSchedules,
    add: "Create schedule",
    save: "Create schedule",
  },
  {
    what: "a budget range",
    issue: "#280",
    url: /\/budgets\/[^/]+\/ranges$/,
    open: async (page) => {
      const budget = await createBudget(page, tag("E2E refused "));
      await openBudget(page, budget.id, budget.name);
      return () => removeBudget(page, budget.id);
    },
    add: "Add range",
    save: "Add range",
    fill: (d) => d.getByLabel("Limit").fill("100"),
    top: (d) => d.getByLabel("Limit"),
  },
];

/** Answer matching writes with a 422, counting them. */
async function refuse(page: Page, url: RegExp) {
  const seen = { count: 0 };
  await page.route(url, async (route) => {
    if (route.request().method() === "GET") return route.fallback();
    seen.count += 1;
    await route.fulfill({ status: 422, json: { error: REFUSAL } });
  });
  return seen;
}

for (const { name, width, height } of SCREENS) {
  test.describe(`refused on a ${name}`, () => {
    for (const flow of FLOWS) {
      test(`${flow.what} shows why (${flow.issue})`, async ({
        authenticatedPage: page,
      }) => {
        const seen = await refuse(page, flow.url);
        await page.setViewportSize({ width, height });
        const cleanUp = await flow.open(page);
        await page.getByRole("button", { name: flow.add }).first().click();
        const d = page.getByRole("dialog", {
          name: flow.title ?? (flow.add as string),
        });
        await (flow.fill ?? fillName)(d);

        const top = (flow.top ?? nameOf)(d);
        const save = d.getByRole("button", { name: flow.save });
        const alert = d.getByRole("alert");
        // Twice, going back to the top field in between: it shows each time.
        for (const attempt of [1, 2]) {
          await top.scrollIntoViewIfNeeded();
          await save.click();
          await expect.poll(() => seen.count).toBe(attempt);
          await expect(alert).toHaveText(REFUSAL);
          await expect(alert).toBeInViewport({ ratio: 1 });
          // Between the dialog's header and its footer, not under the buttons.
          const [a, s] = [await alert.boundingBox(), await save.boundingBox()];
          expect(a!.y + a!.height).toBeLessThanOrEqual(s!.y);
        }
        await cleanUp?.();
      });
    }
  });
}
