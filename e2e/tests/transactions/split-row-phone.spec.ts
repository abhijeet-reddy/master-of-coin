import { test, expect } from "../../fixtures/test-fixtures";
import {
  collectConsoleErrors,
  expectNoConsoleErrors,
} from "../../helpers/assertions";
import { createPerson, openLedger, tag } from "../../helpers/transactions";

/**
 * The split editor on small phones (#195). Beside the amount, the person picker
 * was too narrow for even a short name, so "Arya Stark" read as "Ary...". Its two
 * buttons were wider than the dialog, so the form ran into the gutter (#217).
 */

for (const width of [320, 360, 375]) {
  test(`the split editor shows the person's name at ${width}px (#195)`, async ({
    authenticatedPage: page,
  }) => {
    const errors = collectConsoleErrors(page);
    // 14 characters: longer than the name in the issue, and unique to this run.
    const person = await createPerson(page, tag("Arya ").slice(0, 14));
    await page.setViewportSize({ width, height: 700 });
    await openLedger(page);
    await page
      .getByRole("button", { name: "Add transaction", exact: true })
      .first()
      .click();
    const d = page.getByRole("dialog", { name: "Add transaction" });
    await d.getByLabel("Amount").fill("90");
    await d.getByRole("switch", { name: "Split with others" }).click();
    await d.getByRole("button", { name: "Add person" }).click();
    const picker = d.getByRole("combobox", { name: "Person 1" });
    await picker.click();
    await page.getByRole("option", { name: person.name }).click();

    // The whole name fits: nothing is cut or replaced by an ellipsis.
    const name = picker.getByText(person.name, { exact: true });
    await expect(name).toBeVisible();
    expect(
      await name.evaluate((el) => el.scrollWidth - el.clientWidth),
    ).toBeLessThanOrEqual(0);

    // The chevron is inside the picker, and the picker is above the amount and
    // the remove button, not behind them. Polled: the row slides in.
    const owes = d.getByLabel("Owes");
    const remove = d.getByRole("button", { name: "Remove person 1" });
    await expect(async () => {
      const box = async (l: typeof picker) => (await l.boundingBox())!;
      const [p, chevron, o, r] = await Promise.all(
        [picker, picker.locator("svg"), owes, remove].map(box),
      );
      expect(chevron.x + chevron.width).toBeLessThanOrEqual(p.x + p.width);
      expect(o.y).toBeGreaterThanOrEqual(p.y + p.height);
      expect(o.x + o.width).toBeLessThanOrEqual(r.x);
      expect(r.x + r.width).toBeLessThanOrEqual(p.x + p.width + 1);
    }).toPass({ timeout: 5000 });

    expectNoConsoleErrors(errors);
  });
}

for (const width of [320, 360, 375]) {
  test(`the split editor stays inside the dialog at ${width}px (#217)`, async ({
    authenticatedPage: page,
  }) => {
    const errors = collectConsoleErrors(page);
    await createPerson(page, tag("Arya "));
    await page.setViewportSize({ width, height: 700 });
    await openLedger(page);
    await page
      .getByRole("button", { name: "Add transaction", exact: true })
      .first()
      .click();
    const d = page.getByRole("dialog", { name: "Add transaction" });
    await d.getByLabel("Amount").fill("90");
    await d.getByRole("switch", { name: "Split with others" }).click();
    const add = d.getByRole("button", { name: "Add person" });
    await add.click();
    const equally = d.getByRole("button", { name: "Split equally" });
    await expect(equally).toBeVisible();

    // The form keeps the dialog's gutter on both sides, so nothing scrolls
    // sideways. Polled: the dialog and the new row slide in.
    await expect(async () => {
      const m = await d.locator("form").evaluate((form) => {
        const body = form.parentElement!;
        const edge = body.getBoundingClientRect().left + body.clientLeft;
        const pad = getComputedStyle(body);
        const right = edge + body.clientWidth - parseFloat(pad.paddingRight);
        return {
          scroll: body.scrollWidth - body.clientWidth,
          past: Math.max(
            ...[...form.querySelectorAll("*")].map(
              (el) => el.getBoundingClientRect().right - right,
            ),
          ),
        };
      });
      expect(m.scroll).toBeLessThanOrEqual(0);
      expect(m.past).toBeLessThanOrEqual(1);
    }).toPass({ timeout: 5000 });

    // Both buttons are whole and apart, side by side or one under the other.
    const a = (await add.boundingBox())!;
    const b = (await equally.boundingBox())!;
    expect(a.x + a.width <= b.x || a.y + a.height <= b.y).toBe(true);

    expectNoConsoleErrors(errors);
  });
}
