import { test, expect } from "../../fixtures/test-fixtures";
import { api, tryApi } from "../../helpers/api";
import { collectConsoleErrors, expectNoConsoleErrors } from "../../helpers/assertions";
import { openPeople, openPerson, personRow } from "../../helpers/people";
import { createPerson, tag } from "../../helpers/transactions";

const LONG = "Groceries for the long weekend in Connemara with everyone from the old office";
const reason = (over: object) => ({
  kind: "only_here",
  title: LONG,
  date: "2026-12-01T12:00:00Z",
  transaction_id: "00000000-0000-4000-8000-00000000000a",
  amount: "12345.67",
  provider_amount: null,
  difference: "12345.67",
  ...over,
});

/** The balance here next to the one on Splitwise (#328). The provider is stubbed. */
for (const width of [320, 768, 1280]) {
  test(`a balance check fits at ${width}px and keeps skipped splits apart`, async ({
    authenticatedPage: page,
  }) => {
    const errors = collectConsoleErrors(page);
    await page.setViewportSize({ width, height: 800 });
    const person = await createPerson(page, tag("E2E check "));
    const config = {
      split_provider_id: "00000000-0000-4000-8000-000000000001",
      provider_type: "splitwise",
      external_user_id: "900002",
    };
    const check = {
      person_id: person.id,
      person_name: person.name,
      provider_type: "splitwise",
      matches: false,
      unavailable: null,
      currencies: [
        {
          currency: "EUR",
          balance: "24691.34",
          provider_balance: "-98765.43",
          difference: "123456.77",
          reasons: [
            reason({ cause: "sync_skipped" }),
            reason({
              kind: "amounts_differ",
              transaction_id: "00000000-0000-4000-8000-00000000000b",
              external_expense_id: "51",
              expense_url: "https://www.splitwise.com/expenses/51",
              provider_amount: "-98765.43",
            }),
          ],
          unexplained: "0.00",
        },
      ],
    };
    const people = await api<object[]>(page, "GET", "/people");
    await page.route("**/api/v1/people", (r) =>
      r.fulfill({
        json: people.map((p) =>
          (p as { id: string }).id === person.id ? { ...p, split_config: config } : p,
        ),
      }),
    );
    await page.route("**/api/v1/people/balance-checks", (r) => r.fulfill({ json: [check] }));
    await page.route(`**/api/v1/people/${person.id}/split-config`, (r) =>
      r.fulfill({ json: { id: "c1", person_id: person.id, ...config } }),
    );
    await page.route(`**/api/v1/people/${person.id}/balance-check`, (r) =>
      r.fulfill({ json: check }),
    );

    await openPeople(page, `q=${encodeURIComponent(person.name)}`);
    await expect(personRow(page, person.name)).toContainText(/Differs from Splitwise by .*123/);

    await openPerson(page, person.id, person.name);
    const panel = page.getByRole("region", { name: "Balance check" });
    await expect(panel.getByText("Balances differ")).toBeVisible();
    const skipped = panel.getByRole("list", { name: "Not synced on purpose in EUR" });
    await expect(skipped.getByRole("listitem")).toHaveCount(1);
    await expect(skipped).toContainText("Sync skipped");
    const others = panel.getByRole("list", { name: "What differs in EUR" });
    await expect(others.getByRole("link", { name: `${LONG} on Splitwise` })).toBeVisible();

    await expect(async () => {
      const cut = await panel.evaluate((el) => {
        const { right } = el.getBoundingClientRect();
        return [...el.querySelectorAll("dd, li *, p, button")]
          .filter(
            (n) =>
              n.getBoundingClientRect().right > right + 0.5 ||
              (n.matches("dd") && n.scrollWidth > n.clientWidth),
          )
          .map((n) => n.textContent);
      });
      expect(cut).toEqual([]);
    }).toPass();
    expectNoConsoleErrors(errors);
    await tryApi(page, "DELETE", `/people/${person.id}`);
  });
}
