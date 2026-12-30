import type { Locator, Page } from "@playwright/test";
import { test, expect } from "../../fixtures/test-fixtures";
import {
  collectConsoleErrors,
  expectNoConsoleErrors,
} from "../../helpers/assertions";
import { tryApi } from "../../helpers/api";
import {
  createCategory,
  removeCategory,
  type CategoryData,
} from "../../helpers/categories";
import { createPerson, openLedger, tag } from "../../helpers/transactions";

/**
 * Searchable pickers with long lists (#361). The list was cut off after about
 * ten options and did not scroll. In a dialog the scroll lock also cancels wheel
 * and touch scrolls outside the dialog, and the picker is rendered outside it.
 * This needs a browser: jsdom has no layout.
 */

const COUNT = 24;
const PHONE = { width: 390, height: 844 };

let made: CategoryData[] = [];

test.beforeEach(async ({ authenticatedPage: page }) => {
  const name = tag("Long ");
  await openLedger(page);
  made = await Promise.all(
    Array.from({ length: COUNT }, (_, i) =>
      createCategory(page, `${name} ${String(i + 1).padStart(2, "0")}`),
    ),
  );
});

test.afterEach(async ({ authenticatedPage: page }) => {
  await Promise.all(made.map((c) => removeCategory(page, c.id)));
});

const search = (page: Page) => page.getByPlaceholder(/^Search categories/);
const list = (page: Page) => page.getByRole("listbox");
const lastOption = (page: Page) => list(page).getByRole("option").last();

/** Open a picker and wait for all its options. */
async function openPicker(page: Page, trigger: Locator) {
  await trigger.click();
  await expect(search(page)).toBeVisible();
  await expect
    .poll(() => list(page).getByRole("option").count())
    .toBeGreaterThan(COUNT);
  await expect(lastOption(page)).not.toBeInViewport();
  await settled(list(page));
}

/** Wait until an element stops moving (dialogs and popovers animate in). */
async function settled(target: Locator) {
  let before = "";
  await expect(async () => {
    const now = JSON.stringify(await target.boundingBox());
    const still = now === before;
    before = now;
    expect(still).toBe(true);
  }).toPass({ intervals: [100], timeout: 5000 });
}

/** The last option is fully inside the list, with the search box still above it. */
async function expectLastInView(page: Page) {
  await expect(async () => {
    const [option, box, input] = await Promise.all(
      [lastOption(page), list(page), search(page)].map(
        async (l) => (await l.boundingBox())!,
      ),
    );
    expect(option.y).toBeGreaterThanOrEqual(box.y - 1);
    expect(option.y + option.height).toBeLessThanOrEqual(
      box.y + box.height + 1,
    );
    expect(input.y + input.height).toBeLessThanOrEqual(box.y + 1);
  }).toPass({ timeout: 5000 });
  await expect(search(page)).toBeInViewport({ ratio: 1 });
  await expect(lastOption(page)).toBeInViewport({ ratio: 1 });
}

async function wheelToEnd(page: Page) {
  await list(page).hover();
  for (let i = 0; i < 6; i++) await page.mouse.wheel(0, 400);
}

/** A real finger drag, so the browser decides whether it may scroll. */
async function swipeToEnd(page: Page) {
  const box = (await list(page).boundingBox())!;
  const cdp = await page.context().newCDPSession(page);
  const x = box.x + box.width / 2;
  const from = box.y + box.height - 20;
  const step = (box.height - 40) / 10;
  for (let swipe = 0; swipe < 10; swipe++) {
    await cdp.send("Input.dispatchTouchEvent", {
      type: "touchStart",
      touchPoints: [{ x, y: from }],
    });
    for (let i = 1; i <= 10; i++)
      await cdp.send("Input.dispatchTouchEvent", {
        type: "touchMove",
        touchPoints: [{ x, y: from - i * step }],
      });
    await cdp.send("Input.dispatchTouchEvent", {
      type: "touchEnd",
      touchPoints: [],
    });
  }
  await cdp.detach();
}

/** Pick the last option with a click and check that the picker shows it. */
async function pickLast(page: Page, trigger: Locator) {
  const name = (await lastOption(page).locator("span").first().textContent())!;
  await lastOption(page).click();
  await expect(list(page)).toBeHidden();
  await expect(trigger).toContainText(name);
}

async function openAddDialog(page: Page) {
  await page
    .getByRole("button", { name: "Add transaction", exact: true })
    .first()
    .click();
  const dialog = page.getByRole("dialog", { name: "Add transaction" });
  await expect(dialog).toBeVisible();
  await settled(dialog);
  return dialog;
}

test("the mouse wheel reaches the last option in a dialog", async ({
  authenticatedPage: page,
}) => {
  const errors = collectConsoleErrors(page);
  await openLedger(page);
  const d = await openAddDialog(page);
  const trigger = d.getByRole("combobox", { name: "Category" });
  await openPicker(page, trigger);
  await wheelToEnd(page);
  await expectLastInView(page);
  await pickLast(page, trigger);
  expectNoConsoleErrors(errors);
});

test("the mouse wheel reaches the last option on a page", async ({
  authenticatedPage: page,
}) => {
  await openLedger(page);
  const trigger = page
    .getByRole("complementary", { name: "Search and filter" })
    .getByRole("combobox", { name: "Category" });
  await openPicker(page, trigger);
  await wheelToEnd(page);
  await expectLastInView(page);
  await pickLast(page, trigger);
});

test("the arrow keys reach the last option", async ({
  authenticatedPage: page,
}) => {
  await openLedger(page);
  const d = await openAddDialog(page);
  const trigger = d.getByRole("combobox", { name: "Category" });
  await openPicker(page, trigger);
  const steps = (await list(page).getByRole("option").count()) - 1;
  for (let i = 0; i < steps; i++) await page.keyboard.press("ArrowDown");
  await expect(lastOption(page)).toHaveAttribute("aria-selected", "true");
  await expectLastInView(page);
  const name = (await lastOption(page).locator("span").first().textContent())!;
  await page.keyboard.press("Enter");
  await expect(trigger).toContainText(name);
});

test("a picker for several options scrolls in a dialog", async ({
  authenticatedPage: page,
}) => {
  await page.goto("/budgets");
  await page.waitForLoadState("networkidle");
  await page.getByRole("button", { name: "Create budget" }).first().click();
  const d = page.getByRole("dialog", { name: "Create budget" });
  await expect(d).toBeVisible();
  await settled(d);
  const trigger = d.getByRole("combobox", { name: "Categories" });
  await openPicker(page, trigger);
  await wheelToEnd(page);
  await expectLastInView(page);
  const name = (await lastOption(page).locator("span").nth(1).textContent())!;
  await lastOption(page).click();
  await expect(lastOption(page)).toHaveAttribute("aria-checked", "true");
  await expect(trigger).toContainText(name);
});

test("a short list has no scrollbar and no empty space", async ({
  authenticatedPage: page,
}) => {
  await page.route("**/api/v1/categories", (route) =>
    route.fulfill({ json: made.slice(0, 3) }),
  );
  await openLedger(page);
  const d = await openAddDialog(page);
  await d.getByRole("combobox", { name: "Category" }).click();
  await expect(list(page).getByRole("option")).toHaveCount(4); // and "None"
  // Polled: the panel scales up as it opens.
  await expect(async () => {
    const m = await list(page).evaluate((el) => {
      const panel = el.closest("[data-radix-popper-content-wrapper]")!;
      const last = [...el.querySelectorAll("[role=option]")].pop()!;
      return {
        hidden: el.scrollHeight - el.clientHeight,
        below:
          panel.getBoundingClientRect().bottom -
          last.getBoundingClientRect().bottom,
      };
    });
    expect(m.hidden).toBeLessThanOrEqual(0);
    expect(m.below).toBeLessThanOrEqual(6); // the list's padding and the border
  }).toPass({ timeout: 5000 });
});

test.describe("on a touch screen", () => {
  for (const { where, viewport } of [
    { where: "a dialog on a phone", viewport: PHONE },
    { where: "a page on a tablet", viewport: { width: 1280, height: 800 } },
  ]) {
    test(`a swipe reaches the last option in ${where}`, async ({
      browser,
      contextOptions,
      // Opens the page that makes and removes the categories.
      authenticatedPage: _owner,
    }) => {
      const context = await browser.newContext({
        ...contextOptions,
        storageState: "./auth/storage-state.json",
        viewport,
        hasTouch: true,
        isMobile: true,
      });
      try {
        const page = await context.newPage();
        await openLedger(page);
        const scope =
          viewport === PHONE
            ? await openAddDialog(page)
            : page.getByRole("complementary", { name: "Search and filter" });
        const trigger = scope.getByRole("combobox", { name: "Category" });
        await openPicker(page, trigger);
        await swipeToEnd(page);
        await expectLastInView(page);
        await pickLast(page, trigger);
      } finally {
        await context.close();
      }
    });
  }

  test("the list stays above an open keyboard on a phone", async ({
    browser,
    contextOptions,
    authenticatedPage: owner,
  }) => {
    const person = await createPerson(owner, tag("Arya "));
    const context = await browser.newContext({
      ...contextOptions,
      storageState: "./auth/storage-state.json",
      viewport: PHONE,
      hasTouch: true,
      isMobile: true,
    });
    try {
      const page = await context.newPage();
      // A phone keyboard shrinks the visual viewport and leaves the page's own
      // size alone. Headless Chrome has no keyboard, so stand in for that part.
      await page.addInitScript(() => {
        const real = window.visualViewport!;
        const fake = new EventTarget() as unknown as Record<string, unknown>;
        let keyboard = 0;
        const read = (key: string, value: () => number) =>
          Object.defineProperty(fake, key, { get: value });
        read("width", () => real.width);
        read("height", () => real.height - keyboard);
        for (const key of [
          "offsetLeft",
          "offsetTop",
          "pageLeft",
          "pageTop",
          "scale",
        ] as const)
          read(key, () => real[key]);
        Object.defineProperty(window, "visualViewport", { value: fake });
        Object.assign(window, {
          openKeyboard: (height: number) => {
            keyboard = height;
            (fake as unknown as EventTarget).dispatchEvent(new Event("resize"));
          },
        });
      });
      const keyboard = 336;
      await openLedger(page);
      const d = await openAddDialog(page);
      const trigger = d.getByRole("combobox", { name: "Category" });
      await openPicker(page, trigger);
      const setKeyboard = (height: number) =>
        page.evaluate(
          (h) =>
            (
              window as unknown as { openKeyboard: (h: number) => void }
            ).openKeyboard(h),
          height,
        );
      const expectAboveKeyboard = () =>
        expect(async () => {
          const box = (await list(page).boundingBox())!;
          const input = (await page.locator("[cmdk-input]").boundingBox())!;
          expect(input.y).toBeGreaterThanOrEqual(0);
          expect(box.y + box.height).toBeLessThanOrEqual(
            PHONE.height - keyboard,
          );
          expect(box.height).toBeGreaterThan(44); // more than one option
        }).toPass({ timeout: 5000 });

      await setKeyboard(keyboard);
      await expectAboveKeyboard();
      await swipeToEnd(page);
      await expectLastInView(page);
      await pickLast(page, trigger);
      await setKeyboard(0);

      // This picker is low on the screen, so the keyboard covers its button.
      await d.getByLabel("Amount").fill("90");
      await d.getByRole("switch", { name: "Split with others" }).click();
      await d.getByRole("button", { name: "Add person" }).click();
      const low = d.getByRole("combobox", { name: "Person 1" });
      await low.scrollIntoViewIfNeeded();
      await settled(low);
      const button = (await low.boundingBox())!;
      expect(button.y).toBeGreaterThan(PHONE.height - keyboard);
      await low.click();
      await setKeyboard(keyboard);
      await expectAboveKeyboard();
      await page.getByPlaceholder("Search people").fill(person.name);
      await page.getByRole("option", { name: person.name }).click();
      await expect(low).toContainText(person.name);
    } finally {
      await context.close();
      await tryApi(owner, "DELETE", `/people/${person.id}`);
    }
  });
});
