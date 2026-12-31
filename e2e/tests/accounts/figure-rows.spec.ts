import { test, expect } from "../../fixtures/test-fixtures";
import {
  createAccount,
  removeAccount,
  uniqueName,
} from "../../helpers/accounts";
import { api, tryApi } from "../../helpers/api";
import {
  collectConsoleErrors,
  expectNoConsoleErrors,
} from "../../helpers/assertions";
import { createCategory, removeCategory } from "../../helpers/categories";
import { removePerson } from "../../helpers/people";
import { createPerson } from "../../helpers/transactions";
import type { Locator, Page } from "@playwright/test";

/**
 * The rows of figures on the other pages (#268). Equal cells hid whatever did
 * not fit, so long amounts lost their last digits on phones, tablets and
 * laptops. total-panel.spec.ts covers the rows fixed before these.
 */
const WIDTHS = [320, 390, 761, 1181, 1280, 1440];
const OPENING = 1234567.89;
const COST = 1234557.89;
const OWED = 1034557.89;

interface Fixture {
  accountId: string;
  categoryId: string;
  personId: string;
}

/** Pixels of figure hidden by its cell, and of cell past the end of the row. */
const measure = (group: Locator) =>
  group.evaluate((dl) => {
    const end = dl.getBoundingClientRect().right;
    const figures = [...dl.querySelectorAll("data")].map((figure) => {
      const text = document.createRange();
      text.selectNodeContents(figure);
      return {
        digits: figure.textContent!.replace(/\D/g, "").length,
        cut:
          text.getBoundingClientRect().right -
          figure.closest("dd")!.getBoundingClientRect().right,
      };
    });
    return {
      long: figures.filter((f) => f.digits >= 9).length,
      cut: Math.max(...figures.map((f) => f.cut)),
      past: Math.max(
        ...[...dl.children].map((c) => c.getBoundingClientRect().right - end),
      ),
    };
  });

/** Every figure in the group is whole at every width; `long` of them are in the millions. */
async function expectWhole(page: Page, name: string | RegExp, long: number) {
  const group = page.locator("dl").and(page.getByLabel(name, { exact: true }));
  for (const width of WIDTHS) {
    await page.setViewportSize({ width, height: 800 });
    // Polled: some figures count up when the page opens.
    await expect(async () => {
      const m = await measure(group);
      expect(m.long, "long figures").toBeGreaterThanOrEqual(long);
      expect(m.cut, `${name} cut at ${width}px`).toBeLessThanOrEqual(0.5);
      expect(m.past, `${name} too wide at ${width}px`).toBeLessThanOrEqual(0.5);
    }).toPass({ timeout: 5000 });
  }
}

/** An account and one expense, both over a million, most of it owed back by one person. */
async function withLongAmounts(page: Page, run: (f: Fixture) => Promise<void>) {
  const account = await createAccount(page, uniqueName("E2E Long"), {
    balance: OPENING,
  });
  const person = await createPerson(page, uniqueName("E2E Owes"));
  const category = await createCategory(page, uniqueName("E2E Costly"));
  const tx = await api<{ id: string }>(page, "POST", "/transactions", {
    account_id: account.id,
    category_id: category.id,
    title: uniqueName("E2E House"),
    amount: -COST,
    date: new Date().toISOString(),
    splits: [{ person_id: person.id, amount: OWED }],
  });
  try {
    await run({
      accountId: account.id,
      categoryId: category.id,
      personId: person.id,
    });
  } finally {
    await tryApi(page, "DELETE", `/transactions/${tx.id}`);
    await removePerson(page, person.id);
    await removeCategory(page, category.id);
    await removeAccount(page, account.id);
  }
}

const PAGES: {
  name: string;
  path: (f: Fixture) => string;
  groups: [label: string | RegExp, long: number][];
}[] = [
  { name: "dashboard", path: () => "/", groups: [["Debt totals", 1]] },
  { name: "people", path: () => "/people", groups: [["Debt overview", 1]] },
  {
    name: "person",
    path: (f) => `/people/${f.personId}`,
    groups: [
      ["History summary", 1],
      [/^Shared with .*, totals, in /, 1],
    ],
  },
  {
    name: "transactions",
    path: () => "/transactions",
    groups: [[/ totals, all accounts, transfers excluded$/, 2]],
  },
  {
    name: "account",
    path: (f) => `/accounts/${f.accountId}`,
    groups: [[/^This account, /, 2]],
  },
  {
    name: "category",
    path: (f) => `/categories/${f.categoryId}`,
    groups: [
      ["Spend summary", 3],
      [/^E2E Costly .* totals, in /, 1],
    ],
  },
  {
    name: "cash flow report",
    path: () => "/reports?tab=cashflow",
    groups: [
      ["Period totals", 2],
      ["Daily spend", 2],
    ],
  },
];

for (const { name, path, groups } of PAGES) {
  test(`${name}: long figures are whole at every width (#268)`, async ({
    authenticatedPage: page,
  }) => {
    await withLongAmounts(page, async (f) => {
      await page.goto(path(f));
      for (const [label, long] of groups) await expectWhole(page, label, long);
    });
  });
}

/** No bank is connected in these tests, so its answers are stubbed. */
const PROVIDER_ID = "11111111-1111-4111-8111-111111111111";
const JOB_ID = "22222222-2222-4222-8222-222222222222";
const NOW = new Date().toISOString();
const BALANCE = {
  current: "2234567.89",
  available: null,
  currency: "EUR",
  updated_at: NOW,
};
/** The same at a bank with a payment that has not settled (#368). */
const COMPARED = {
  ...BALANCE,
  comparison: {
    ledger: "1234567.89",
    difference: "2234567.89",
    status: "DIFFERENT",
    explained_by_pending: false,
  },
  pending: {
    status: "AVAILABLE",
    count: 1,
    total: "-1234567.89",
    payments: [
      {
        title:
          "Supercalifragilisticexpialidocious Furniture and Kitchens Limited",
        amount: "-1234567.89",
        currency: "EUR",
        date: NOW,
        ledger_transaction: null,
      },
    ],
  },
};

test("account: the bank comparison is whole at every width (#268)", async ({
  authenticatedPage: page,
}) => {
  const errors = collectConsoleErrors(page);
  const account = await createAccount(page, uniqueName("E2E Linked"), {
    type: "CHECKING",
    balance: OPENING,
  });
  try {
    await page.route(/\/api\/v1\/bank-providers$/, (route) =>
      route.fulfill({
        json: [
          {
            id: PROVIDER_ID,
            account_id: account.id,
            provider_type: "TRUELAYER",
            external_account_id: "bank-1",
            is_active: true,
            last_sync_at: NOW,
            created_at: NOW,
            updated_at: NOW,
            disconnected_at: null,
            consent_expires_at: null,
            reconnect_due: false,
          },
        ],
      }),
    );
    await page.route(/\/bank-providers\/[^/]+\/balance$/, (route) =>
      route.fulfill({ json: COMPARED }),
    );
    await page.route(/\/bank-providers\/[^/]+\/accounts$/, (route) =>
      route.fulfill({ json: [] }),
    );
    await page.goto(`/accounts/${account.id}`);
    await expectWhole(page, "Drift", 4);
    const list = page.getByRole("list", { name: "Pending payments" });
    for (const width of WIDTHS) {
      await page.setViewportSize({ width, height: 800 });
      expect(
        await list.evaluate((ul) => ul.scrollWidth - ul.clientWidth),
        `pending payments too wide at ${width}px`,
      ).toBeLessThanOrEqual(0);
    }
    expectNoConsoleErrors(errors);
  } finally {
    await removeAccount(page, account.id);
  }
});

test("bank sync report: the balance is whole and a long account name stays in its cell (#268)", async ({
  authenticatedPage: page,
}) => {
  const errors = collectConsoleErrors(page);
  const job = { status: "COMPLETED", created_at: NOW, completed_at: NOW };
  await page.route(new RegExp(`/api/v1/jobs/${JOB_ID}$`), (route) =>
    route.fulfill({ json: { ...job, id: JOB_ID, job_type: "BANK_SYNC" } }),
  );
  await page.route(new RegExp(`/bank-providers/sync/${JOB_ID}$`), (route) =>
    route.fulfill({
      json: {
        ...job,
        job_id: JOB_ID,
        result: {
          provider_type: "TRUELAYER",
          account_name: "Everyday spending and household bills, joint account",
          bank_provider_id: PROVIDER_ID,
          account_id: PROVIDER_ID,
          balance: BALANCE,
          transactions: [],
          summary: {
            total_fetched: 12,
            already_imported: 4,
            new_transactions: 8,
          },
        },
      },
    }),
  );
  await page.goto(`/jobs/bank-sync/${JOB_ID}`);
  await expectWhole(page, "Bank sync summary", 1);
  expectNoConsoleErrors(errors);
});
