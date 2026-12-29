import { test, expect } from "../../fixtures/test-fixtures";
import {
  collectConsoleErrors,
  expectNoConsoleErrors,
} from "../../helpers/assertions";
import {
  createAccount,
  openAccounts,
  removeAccount,
  uniqueName,
} from "../../helpers/accounts";

/**
 * The Assets and Liabilities figures in "Total balance" (#203). Three equal
 * cells were narrower than a five-digit amount at 1280px, so the last digit was
 * cut off. The amounts here are longer still, and go below that width too. The
 * figures under net worth, on the dashboard and in the report, were cut the
 * same way on phones (#246), and the dashboard's income and spend on laptops too
 * (#256): the opening balances count as this month's income and spend.
 */
const BALANCES = ["Assets", "Liabilities"];
for (const { path, group, labels, issue } of [
  { path: "/accounts", group: "Totals", labels: BALANCES, issue: "#203" },
  {
    path: "/",
    group: "Assets and liabilities",
    labels: BALANCES,
    issue: "#246",
  },
  {
    path: "/reports?tab=net-worth",
    group: "Change over the period",
    labels: BALANCES,
    issue: "#246",
  },
  {
    path: "/",
    group: /^Income and spend, /,
    labels: [/ income$/, / spend$/],
    issue: "#256",
  },
]) {
  test(`the totals on ${path} show the full amount at every width (${issue})`, async ({
    authenticatedPage: page,
  }) => {
    const errors = collectConsoleErrors(page);
    const made = [
      await createAccount(page, uniqueName("E2E Big"), { balance: 1234567.89 }),
      await createAccount(page, uniqueName("E2E Owed"), {
        type: "CREDIT_CARD",
        balance: -234567.89,
      }),
    ];

    try {
      await page.goto(path);
      const totals = page.getByLabel(group, { exact: true });

      for (const width of [320, 360, 761, 1181, 1280, 1440, 1920]) {
        await page.setViewportSize({ width, height: 800 });
        for (const label of labels) {
          // The first match: "12M avg spend" comes after this month's spend.
          const value = totals
            .getByRole("term")
            .filter({ hasText: label })
            .first()
            .locator("xpath=following-sibling::dd[1]");
          // Polled: the figure counts up when the page opens.
          await expect(async () => {
            const { digits, lost } = await value.evaluate((dd) => {
              const figure = dd.querySelector("data")!;
              const text = document.createRange();
              text.selectNodeContents(figure);
              return {
                digits: figure.textContent!.replace(/\D/g, "").length,
                lost:
                  text.getBoundingClientRect().right -
                  dd.getBoundingClientRect().right,
              };
            });
            expect(digits).toBeGreaterThanOrEqual(8);
            expect(lost, `${label} at ${width}px`).toBeLessThanOrEqual(0.5);
          }).toPass({ timeout: 5000 });
        }
      }
      expectNoConsoleErrors(errors);
    } finally {
      for (const acc of made) await removeAccount(page, acc.id);
    }
  });
}

/** Four ordinary figures keep two rows of two on a phone, not three and one (#256). */
test("income and spend stay two by two on a phone (#256)", async ({
  authenticatedPage: page,
}) => {
  // Fixed figures: other specs leave large amounts in the shared user's month.
  await page.route(/\/analytics\/monthly\?/, (route) =>
    route.fulfill({
      json: [
        { month: "2026-05", income: "250.00", spend: "40.50", net: "209.50" },
      ],
    }),
  );
  await page.goto("/");
  const cells = page.getByLabel(/^Income and spend, /).locator("> div");
  await expect(cells).toHaveCount(4);

  for (const width of [390, 430, 760]) {
    await page.setViewportSize({ width, height: 800 });
    await expect(async () => {
      const tops = await cells.evaluateAll((all) =>
        all.map((cell) => (cell as HTMLElement).offsetTop),
      );
      expect(tops[1], `row one at ${width}px`).toBe(tops[0]);
      expect(tops[2], `row two at ${width}px`).toBeGreaterThan(tops[0]);
      expect(tops[3], `row two at ${width}px`).toBe(tops[2]);
    }).toPass({ timeout: 5000 });
  }
});

/**
 * The note in the panel header (#245). Title and note were held on one row, so
 * on a phone the end of the note ran past the panel, which cuts it off.
 */
test("the header note is whole at every width (#245)", async ({
  authenticatedPage: page,
}) => {
  const errors = collectConsoleErrors(page);
  await openAccounts(page);

  for (const { title, note } of [
    { title: "Total balance", note: /base, \d+ currenc(y|ies)$/ },
    { title: "Exposure by type", note: /equivalent$/ },
  ]) {
    const head = page
      .getByRole("region", { name: title, exact: true })
      .locator("header");
    await expect(head.getByText(note)).toBeVisible();

    for (const width of [320, 340, 360, 390, 761, 1181, 1440]) {
      await page.setViewportSize({ width, height: 800 });
      // Polled: the panel wipes in when the page opens.
      await expect(async () => {
        const past = await head.evaluate((el) => {
          const text = document.createRange();
          text.selectNodeContents(el);
          const gutter = parseFloat(getComputedStyle(el).paddingRight);
          return (
            text.getBoundingClientRect().right -
            (el.getBoundingClientRect().right - gutter)
          );
        });
        expect(past, `${title} at ${width}px`).toBeLessThanOrEqual(0.5);
      }).toPass({ timeout: 5000 });
    }
  }
  expectNoConsoleErrors(errors);
});

/**
 * The large figure itself (#222). Its size followed the window, not its panel,
 * so at laptop widths the panel cut off the cents. The other pages with a
 * figure this large share the rule.
 */
for (const { path, caption } of [
  { path: "/accounts", caption: /^All accounts, converted to/ },
  { path: "/", caption: /^Total net worth$/ },
  { path: "/reports?tab=net-worth", caption: /^Net worth at/ },
]) {
  test(`the large figure on ${path} is whole at every width (#222)`, async ({
    authenticatedPage: page,
  }) => {
    const errors = collectConsoleErrors(page);
    const acc = await createAccount(page, uniqueName("E2E Large"), {
      balance: 123456789.01,
    });

    try {
      await page.goto(path);
      const block = page.getByText(caption).locator("xpath=..");

      for (const width of [320, 360, 761, 1181, 1280, 1440, 1920]) {
        await page.setViewportSize({ width, height: 800 });
        // Polled: the figure counts up when the page opens.
        await expect(async () => {
          const { digits, lost } = await block.evaluate((el) => {
            const figure = el.querySelector("data")!;
            const text = document.createRange();
            text.selectNodeContents(figure);
            return {
              digits: figure.textContent!.replace(/\D/g, "").length,
              lost:
                text.getBoundingClientRect().right -
                el.getBoundingClientRect().right,
            };
          });
          expect(digits).toBeGreaterThanOrEqual(11);
          expect(lost, `cut at ${width}px`).toBeLessThanOrEqual(0.5);
        }).toPass({ timeout: 5000 });
      }
      expectNoConsoleErrors(errors);
    } finally {
      await removeAccount(page, acc.id);
    }
  });
}
