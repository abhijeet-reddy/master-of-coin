import { test, expect } from "../../fixtures/test-fixtures";
import type { Page } from "@playwright/test";
import {
  collectConsoleErrors,
  expectNoConsoleErrors,
} from "../../helpers/assertions";
import {
  createPerson,
  openLedger,
  spendingAccounts,
  tag,
} from "../../helpers/transactions";

/**
 * Split groups end to end (#107).
 *
 * ⛔ EVERY CASE HERE EXISTS BECAUSE A MONEY BUG REACHED THE BRANCH AND NO TEST SAW IT.
 * The unit suites assert the rules in isolation; these assert the two things neither can:
 * what a real browser does to a real database, and what the HTTP API accepts and refuses.
 *
 * ⇒ The division of labour, decided 2026-12-12: **the frontend calculates shares, the
 * backend validates them.** So the dialog cases below are the only coverage of the
 * arithmetic actually reaching storage, and the API cases are the only coverage of the
 * refusals a client could bypass.
 *
 * ⛔ WHAT THESE TESTS CANNOT SEE, PRE-REGISTERED SO IT IS NOT MISTAKEN FOR COVERAGE:
 *
 *  - **Provider push.** Nothing here reaches Splitwise or SplitPro. A split that stores
 *    correctly and pushes wrongly passes every case below.
 *  - **Same-session membership staleness.** `useSplitGroups` uses `staleTime: 0`, which
 *    narrows the stale window to one refetch; it does not close it, because `pickGroup`
 *    reads the cache synchronously. Case 7 asserts only the part that IS closed (a fresh
 *    open sees a change made elsewhere).
 *  - **The error CODE.** `validator` 0.18.1 prints a `ValidationError`'s message when one
 *    is set and its code only when none is (`src/display_impl.rs:5-13`), and every refusal
 *    in `validate_splits_sum` sets a message. So `amount_scale_too_fine` never reaches the
 *    client and cannot be asserted; the message substring is the discriminator instead,
 *    and it discriminates between the three refusals just as well.
 */

const API = process.env.E2E_API ?? "/api/v1";

interface Person {
  id: string;
  name: string;
}

interface Group {
  id: string;
  name: string;
}

interface StoredSplit {
  person_id: string;
  amount: string;
}

interface StoredTx {
  id: string;
  split_group_id: string | null;
  splits?: StoredSplit[];
}

const unwrap = <T>(body: unknown): T =>
  (body && typeof body === "object" && "data" in body
    ? (body as { data: T }).data
    : body) as T;

async function token(page: Page): Promise<string> {
  if (page.url() === "about:blank") {
    await page.goto("/transactions");
    await page.waitForLoadState("networkidle");
  }
  return (await page.evaluate(() => localStorage.getItem("auth_token"))) ?? "";
}

/**
 * A request that does NOT assert success, because half these cases are about refusals.
 *
 * ⛔ `helpers/transactions.ts` has a `call` that asserts `res.ok()` and throws on a 422,
 * which makes every refusal case unwritable through it. This returns the status and the
 * body text so the refusal itself can be the assertion.
 */
async function raw(
  page: Page,
  method: "GET" | "POST" | "PUT",
  path: string,
  data?: unknown,
): Promise<{ status: number; text: string; json: unknown }> {
  const headers = { Authorization: `Bearer ${await token(page)}` };
  const url = `${API}${path}`;
  const res =
    method === "GET"
      ? await page.request.get(url, { headers })
      : method === "POST"
        ? await page.request.post(url, { headers, data })
        : await page.request.put(url, { headers, data });
  const text = await res.text();
  let json: unknown = null;
  try {
    json = JSON.parse(text);
  } catch {
    json = null;
  }
  return { status: res.status(), text, json };
}

async function ok<T>(
  page: Page,
  method: "GET" | "POST" | "PUT",
  path: string,
  data?: unknown,
): Promise<T> {
  const r = await raw(page, method, path, data);
  expect(r.status, `${method} ${path} -> ${r.status}: ${r.text}`).toBeLessThan(300);
  return unwrap<T>(r.json);
}

/** A group with `names.length` members, plus the owner implicitly. */
async function group(page: Page, label: string, count: number) {
  const people: Person[] = [];
  for (let i = 0; i < count; i++) {
    people.push(await createPerson(page, tag(`${label} p${i + 1} `)));
  }
  const g = await ok<Group>(page, "POST", "/split-groups", {
    name: tag(`${label} `),
    person_ids: people.map((p) => p.id),
  });
  return { group: g, people };
}

/** A stored transaction with a group and hand-set (unequal) shares. */
async function txWithShares(
  page: Page,
  title: string,
  amount: number,
  groupId: string,
  shares: { person_id: string; amount: number }[],
) {
  const [account] = await spendingAccounts(page);
  return ok<StoredTx>(page, "POST", "/transactions", {
    account_id: account.id,
    title,
    amount,
    date: new Date().toISOString(),
    split_group_id: groupId,
    splits: shares,
  });
}

const storedShares = async (page: Page, id: string) => {
  const tx = await ok<StoredTx>(page, "GET", `/transactions/${id}`);
  return {
    group: tx.split_group_id,
    // Row order is not part of the contract, so the values are compared as a sorted
    // multiset. The VALUES are still asserted exactly -- nothing here checks a count.
    amounts: (tx.splits ?? []).map((s) => s.amount).sort(),
  };
};

async function openAdd(page: Page) {
  await openLedger(page);
  await page
    .getByRole("button", { name: "Add transaction", exact: true })
    .first()
    .click();
  const d = page.getByRole("dialog", { name: "Add transaction" });
  await expect(d).toBeVisible();
  return d;
}

/** Account, title and amount: the minimum a transaction needs to save. */
async function fillBasics(page: Page, d: ReturnType<Page["getByRole"]>, title: string, amount: string) {
  await d.getByLabel("Account").click();
  await page.getByRole("option").first().click();
  await d.getByLabel("Title").fill(title);
  await d.getByLabel("Amount").fill(amount);
}

async function pickGroup(page: Page, d: ReturnType<Page["getByRole"]>, name: string) {
  await d.getByLabel("Split group").click();
  await page.getByRole("option", { name, exact: true }).click();
}

/** Every "Owes" input, in row order. */
const owes = (d: ReturnType<Page["getByRole"]>) => d.getByLabel("Owes");

test.describe("Split groups: the dialog (#107)", () => {
  /**
   * ⛔ CASE 1 -- THE HEADLINE MONEY BUG (B1). An unrelated edit must not redivide the money.
   *
   * `shareMode` was `useState('equal')` unconditionally, so opening a SAVED group split put
   * the component in equal mode with rows already loaded -- which satisfied the re-derive
   * effect on the first commit and overwrote the stored shares before the owner touched
   * anything. Open a 50/30/10 split of 90.00, fix a typo in the title, save: the rows went
   * out as 22.50 each, 27.50 misallocated, silently, with a 200.
   *
   * ⇒ This is the case that justifies the whole file: the defect is invisible to every
   * unit test that does not MOUNT the component, and no test mounted it.
   */
  test("an unrelated edit preserves hand-set shares", async ({
    authenticatedPage: page,
  }) => {
    const errors = collectConsoleErrors(page);
    const { group: g, people } = await group(page, "E2E sg keep", 3);
    const title = tag("E2E sg keep ");
    const tx = await txWithShares(page, title, -90, g.id, [
      { person_id: people[0].id, amount: 50 },
      { person_id: people[1].id, amount: 30 },
      { person_id: people[2].id, amount: 10 },
    ]);

    await openLedger(page, `q=${encodeURIComponent(title)}`);
    await page.getByRole("button", { name: `More actions for ${title}` }).first().click();
    await page.getByRole("menu").getByRole("menuitem", { name: "Edit" }).click();

    const d = page.getByRole("dialog", { name: "Edit transaction" });
    await expect(d).toBeVisible();
    // The rows as stored, read back through the form. 22.50 here is the bug.
    await expect(owes(d)).toHaveCount(3);
    await expect(owes(d).nth(0)).not.toHaveValue("22.50");
    const shown = await owes(d).evaluateAll((els) =>
      els.map((e) => (e as HTMLInputElement).value).sort(),
    );
    expect(shown).toEqual(["10.00", "30.00", "50.00"]);

    await d.getByLabel("Title").fill(`${title} edited`);
    await d.getByRole("button", { name: "Save changes" }).click();
    await expect(d).toBeHidden();

    expect(await storedShares(page, tx.id)).toEqual({
      group: g.id,
      amounts: ["10.00", "30.00", "50.00"],
    });
    expectNoConsoleErrors(errors);
  });

  /**
   * ⛔ CASE 2 -- THE OPPOSITE POLARITY, WHICH IS WHY CASE 1 IS NOT ENOUGH.
   *
   * Case 1 REQUIRES that nothing changes. A test suite made only of those passes if the
   * arithmetic is deleted outright. This one REQUIRES a change: pick a group, then correct
   * the amount, and the shares must follow -- otherwise the payer silently absorbs the
   * difference, because the rows are always submitted.
   */
  test("correcting the amount after picking a group re-divides it", async ({
    authenticatedPage: page,
  }) => {
    const { group: g } = await group(page, "E2E sg rederive", 3);
    const d = await openAdd(page);
    await fillBasics(page, d, tag("E2E sg rederive "), "90");
    await d.getByRole("switch", { name: "Split with others" }).click();
    await pickGroup(page, d, g.name);

    // 90.00 four ways (three members plus the payer) is exact.
    await expect(owes(d)).toHaveCount(3);
    for (let i = 0; i < 3; i++) await expect(owes(d).nth(i)).toHaveValue("22.50");

    await d.getByLabel("Amount").fill("100");
    for (let i = 0; i < 3; i++) await expect(owes(d).nth(i)).toHaveValue("25.00");
  });

  /**
   * ⛔ CASE 3 -- "SPLIT EQUALLY" IS A HAND SET, SO A LATER AMOUNT EDIT MUST NOT UNDO IT (B8).
   *
   * `setValue` fires no DOM event, so the rows' `onInput` never ran and the mode stayed
   * `equal` -- then the next amount edit re-derived over the division the owner had just
   * asked for.
   *
   * ⇒ 100.01 is chosen because it is where the two rules VISIBLY DIVERGE, and a round
   * amount would make this test pass either way:
   *   `equalSplits(100.01, 3)`      -> 25.01 / 25.00 / 25.00   (payer keeps the floor)
   *   `equalGroupShares(100.01, 3)` -> 25.01 / 25.01 / 25.01   (payer keeps 24.98)
   * Row 1 is 25.01 under both, so **row 2 is the discriminator**: 25.00 means the hand set
   * survived, 25.01 means it was re-derived.
   */
  test("Split equally survives a later amount change", async ({
    authenticatedPage: page,
  }) => {
    const { group: g } = await group(page, "E2E sg equally", 3);
    const d = await openAdd(page);
    await fillBasics(page, d, tag("E2E sg equally "), "100.01");
    await d.getByRole("switch", { name: "Split with others" }).click();
    await pickGroup(page, d, g.name);
    for (let i = 0; i < 3; i++) await expect(owes(d).nth(i)).toHaveValue("25.01");

    await d.getByRole("button", { name: "Split equally" }).click();
    await expect(owes(d).nth(0)).toHaveValue("25.01");
    await expect(owes(d).nth(1)).toHaveValue("25.00");

    await d.getByLabel("Amount").fill("100.02");
    // ⛔ The assertion that fails if the mode reverted to `equal`.
    await expect(owes(d).nth(1)).toHaveValue("25.00");
  });

  /**
   * ⛔ CASE 4 -- A MEMBERLESS GROUP MUST NOT WIPE THE ROWS (B3).
   *
   * `pickGroup` called `replace([])`, and `planSubmit` sends `splits` whenever the array
   * exists (`!![]` is `true`), so `splits: []` went to the server, every stored row was
   * deleted behind a `warn!` with a 200, and the sync records cascaded with them -- the
   * provider expense still bills everyone and nothing in MOC points at it.
   *
   * `groupOptions` offers every group with no membership filter, so an empty group is one
   * click away.
   */
  test("picking a memberless group leaves the shares alone and says why", async ({
    authenticatedPage: page,
  }) => {
    const empty = await ok<Group>(page, "POST", "/split-groups", {
      name: tag("E2E sg empty "),
      person_ids: [],
    });
    const friend = await createPerson(page, tag("E2E sg friend "));

    const d = await openAdd(page);
    await fillBasics(page, d, tag("E2E sg empty pick "), "24");
    await d.getByRole("switch", { name: "Split with others" }).click();
    await d.getByRole("button", { name: "Add person" }).click();
    await d.getByRole("combobox", { name: "Person 1" }).click();
    await page.getByRole("option", { name: friend.name }).click();
    await owes(d).nth(0).fill("12.00");

    await pickGroup(page, d, empty.name);

    await expect(owes(d)).toHaveCount(1);
    await expect(owes(d).nth(0)).toHaveValue("12.00");
    await expect(d).toContainText("has no members yet");
  });

  /**
   * ⛔ CASE 5 -- AN AMOUNT TOO SMALL TO SPLIT IS REFUSED, NOT SILENTLY ZEROED (B7).
   *
   * 0.02 across three members gives every member 0.00, which stores a group label with
   * three zero rows and pushes a zero expense. The refusal is the fix; `equalGroupShares`
   * floors at 0 rather than charging anyone.
   */
  test("an amount too small to split is refused with the figures named", async ({
    authenticatedPage: page,
  }) => {
    const { group: g } = await group(page, "E2E sg tiny", 3);
    const d = await openAdd(page);
    await fillBasics(page, d, tag("E2E sg tiny "), "0.02");
    await d.getByRole("switch", { name: "Split with others" }).click();
    await pickGroup(page, d, g.name);

    await d.getByRole("button", { name: "Add transaction" }).click();
    await expect(d).toContainText("cannot be split across 3 people");
    await expect(d).toBeVisible();
  });

  /**
   * ⛔ CASE 6 -- THE REGRESSION GUARD FOR A FIX THAT WAS ITSELF A MONEY BUG (F2).
   *
   * The first version of the client's two-decimal check used an ABSOLUTE 1e-9 tolerance on
   * `Number(v) * 100`. Above ~1.3e5 one ulp of that product exceeds the tolerance, so
   * ordinary two-decimal amounts were refused with "Amounts go to two decimal places":
   * `131072.02 * 100` is `13107201.999999998`. Measured 1,174,405 false rejections over
   * 0.01..200,000.00, the first at **131,072.02** -- and the sweep that cleared the fix only
   * went to 200.00.
   *
   * ⇒ So the value here is the FIRST FAILING ONE by name, not a round number near it. The
   * check now counts decimal places on the string, which has no scale and nothing to tune.
   */
  test("131072.02 saves: the first amount the old tolerance falsely refused", async ({
    authenticatedPage: page,
  }) => {
    const title = tag("E2E sg band ");
    const d = await openAdd(page);
    await fillBasics(page, d, title, "131072.02");
    await d.getByRole("button", { name: "Add transaction" }).click();
    await expect(d).toBeHidden();
    await expect(d).not.toContainText("two decimal places");
  });

  /**
   * ⛔ CASE 7 -- MEMBERSHIP CHANGED ELSEWHERE IS VISIBLE ON THE NEXT OPEN (B5).
   *
   * `useSplitGroups` overrides the global 5-minute `staleTime` with 0. Without it, an agent
   * or a second tab adds a fourth member, the owner logs EUR 100 to that group inside five
   * minutes, and the cached list still says three -- so 25.00 x3 is computed, stored and
   * pushed, the fourth member is billed nothing and the payer absorbs 20.00.
   *
   * ⛔ WHAT THIS DOES NOT ASSERT, AND THE REASON IT CANNOT: the override narrows the window
   * to one refetch, it does not close it. `pickGroup` reads `groups.data` synchronously, so
   * a change made while the dialog is already open is still missable. Asserting that would
   * pin the defect rather than the fix. This case covers the part that IS closed.
   */
  test("a member added elsewhere is used on the next dialog open", async ({
    authenticatedPage: page,
  }) => {
    const { group: g, people } = await group(page, "E2E sg stale", 2);
    const d1 = await openAdd(page);
    await fillBasics(page, d1, tag("E2E sg stale a "), "90");
    await d1.getByRole("switch", { name: "Split with others" }).click();
    await pickGroup(page, d1, g.name);
    // Two members plus the payer: 90.00 three ways.
    await expect(owes(d1)).toHaveCount(2);
    for (let i = 0; i < 2; i++) await expect(owes(d1).nth(i)).toHaveValue("30.00");
    await d1.getByRole("button", { name: "Cancel" }).click();

    const third = await createPerson(page, tag("E2E sg stale p3 "));
    await ok(page, "PUT", `/split-groups/${g.id}/members`, {
      person_ids: [...people.map((p) => p.id), third.id],
    });

    const d2 = await openAdd(page);
    await fillBasics(page, d2, tag("E2E sg stale b "), "90");
    await d2.getByRole("switch", { name: "Split with others" }).click();
    await pickGroup(page, d2, g.name);
    // Three members plus the payer: the new membership, not the cached one.
    await expect(owes(d2)).toHaveCount(3);
    for (let i = 0; i < 3; i++) await expect(owes(d2).nth(i)).toHaveValue("22.50");
  });
});

/**
 * The HTTP API, which a client can bypass the dialog entirely to reach. Every refusal below
 * ships with an acceptance case one step inside the same boundary -- a suite of refusals
 * alone passes when the endpoint is broken shut.
 */
test.describe("Split groups: the API refuses and accepts at the boundary (#107)", () => {
  /**
   * ⛔ B2 -- AN AMOUNT-ONLY UPDATE IS CHECKED AGAINST THE SPLITS ALREADY STORED.
   *
   * `validate_splits_sum` ran on the splits in the REQUEST. An amount-only PUT carries
   * none, so the check passed on an empty slice and the amount dropped below the stored
   * rows: 90.00 of shares on an 80.00 transaction, the payer owed -10.00, and the provider
   * push billed more than the expense.
   */
  test("lowering the amount below the stored shares is refused, and nothing moves", async ({
    authenticatedPage: page,
  }) => {
    const { group: g, people } = await group(page, "E2E sg b2", 3);
    const tx = await txWithShares(page, tag("E2E sg b2 "), -90, g.id, [
      { person_id: people[0].id, amount: 50 },
      { person_id: people[1].id, amount: 30 },
      { person_id: people[2].id, amount: 10 },
    ]);
    const before = await storedShares(page, tx.id);

    const r = await raw(page, "PUT", `/transactions/${tx.id}`, { amount: -80 });
    expect(r.status).toBe(422);
    expect(r.text).toContain("cannot exceed transaction amount");
    // ⛔ The refusal is worthless if it half-wrote. Group AND rows, both unchanged.
    expect(await storedShares(page, tx.id)).toEqual(before);
  });

  test("lowering it to exactly the split total is accepted", async ({
    authenticatedPage: page,
  }) => {
    // One step inside the boundary: the comparison is `total > limit`, so equality passes.
    // Without this case, widening the guard to `>=` would break a legitimate save silently.
    const { group: g, people } = await group(page, "E2E sg b2ok", 2);
    const tx = await txWithShares(page, tag("E2E sg b2ok "), -100, g.id, [
      { person_id: people[0].id, amount: 30 },
      { person_id: people[1].id, amount: 20 },
    ]);
    const r = await raw(page, "PUT", `/transactions/${tx.id}`, { amount: -50 });
    expect(r.status, r.text).toBeLessThan(300);
    expect(await storedShares(page, tx.id)).toEqual({
      group: g.id,
      amounts: ["20.00", "30.00"],
    });
  });

  /**
   * ⛔ A COMPUTED AMOUNT IS REFUSED, NOT ROUNDED -- WITH OR WITHOUT SPLITS.
   *
   * The scale check sat BELOW the `splits.is_empty()` early return, so
   * `POST {"amount": -33.333333333333336}` with no splits returned `Ok(())` and Postgres
   * stored -33.33. `decimal.rs` states in bold that a computed number is rejected, not
   * rounded; on that one path it was rounded, silently.
   */
  test("a computed amount is refused with no splits sent", async ({
    authenticatedPage: page,
  }) => {
    const [account] = await spendingAccounts(page);
    const r = await raw(page, "POST", "/transactions", {
      account_id: account.id,
      title: tag("E2E sg scale "),
      amount: -33.333333333333336,
      date: new Date().toISOString(),
    });
    expect(r.status).toBe(422);
    expect(r.text).toContain("finer than a cent");
  });

  test("a two-decimal amount on the same path is accepted", async ({
    authenticatedPage: page,
  }) => {
    // The acceptance twin: a scale check that refuses everything would pass the case above.
    const [account] = await spendingAccounts(page);
    const r = await raw(page, "POST", "/transactions", {
      account_id: account.id,
      title: tag("E2E sg scale ok "),
      amount: -33.33,
      date: new Date().toISOString(),
    });
    expect(r.status, r.text).toBeLessThan(300);
  });

  /**
   * ⛔ A PERSON OUTSIDE THE GROUP IS REFUSED, AND THE MESSAGE MUST NOT LEAK A UUID.
   *
   * Four sites formatted a bare `person_id` into owner-facing text. The fix logs the id and
   * shows a name, or "someone no longer in your people list" when there is none -- so the
   * absence of a UUID in the body is the assertion, not the presence of any particular word.
   */
  test("splitting with someone outside the group is refused without leaking an id", async ({
    authenticatedPage: page,
  }) => {
    const { group: g } = await group(page, "E2E sg stranger", 2);
    const outsider = await createPerson(page, tag("E2E sg outsider "));
    const [account] = await spendingAccounts(page);

    const r = await raw(page, "POST", "/transactions", {
      account_id: account.id,
      title: tag("E2E sg stranger "),
      amount: -60,
      date: new Date().toISOString(),
      split_group_id: g.id,
      splits: [{ person_id: outsider.id, amount: 20 }],
    });
    expect(r.status).toBe(422);
    expect(r.text).toMatch(/[Nn]ot a member|outside|does not belong/);
    expect(
      r.text,
      `⛔ a raw UUID reached the owner: ${r.text}`,
    ).not.toMatch(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/);
  });

  /**
   * Clearing a group has to be possible, and it needs an EXPLICIT null: the server reads an
   * absent field as "leave it alone", so `undefined` would make clearing silently impossible.
   */
  test("an explicit null clears the group and its rows", async ({
    authenticatedPage: page,
  }) => {
    const { group: g, people } = await group(page, "E2E sg clear", 2);
    const tx = await txWithShares(page, tag("E2E sg clear "), -40, g.id, [
      { person_id: people[0].id, amount: 10 },
      { person_id: people[1].id, amount: 10 },
    ]);
    const r = await raw(page, "PUT", `/transactions/${tx.id}`, {
      split_group_id: null,
      splits: [],
    });
    expect(r.status, r.text).toBeLessThan(300);
    expect(await storedShares(page, tx.id)).toEqual({ group: null, amounts: [] });
  });
});
