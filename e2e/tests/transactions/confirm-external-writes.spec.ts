import { test, expect } from "../../fixtures/test-fixtures";
import { createTx, tag } from "../../helpers/transactions";

/**
 * Confirming writes outside Master of Coin (#114). The test stack has no split provider,
 * so the server's 428 is played by the test; the rest is the real app.
 */

const LIST = {
  error: "Nothing was saved yet.",
  confirm_with: "confirmed 42ce8f8238d67e4f",
  writes: [
    {
      action: "update",
      summary: "Update “Dinner” on Splitwise",
      currency: "EUR",
      changes: [{ field: "total", before: "30.00", after: "45.00" }],
      people: [
        { name: "Arya", owes_before: "10.00", owes_after: "15.00", change: "5.00" },
      ],
    },
  ],
};

for (const width of [1280, 390, 320]) {
  test(`an edit waits for the confirmation at ${width}px`, async ({ page }) => {
    await page.setViewportSize({ width, height: 740 });
    const row = await createTx(page, tag("Confirm"), -30);
    const headers: string[] = [];
    await page.route(/\/api\/v1\/transactions\/[^/]+$/, async (route) => {
      if (route.request().method() !== "PUT") return route.continue();
      const mode = route.request().headers()["x-external-writes"];
      headers.push(mode);
      if (mode === "ask") return route.fulfill({ status: 428, json: LIST });
      // The real server refuses writes it did not list; there are none here.
      return route.continue();
    });

    await page.goto(`/transactions/${row.id}`);
    await page.getByRole("button", { name: "Edit", exact: true }).first().click();
    const form = page.getByRole("dialog", { name: /edit transaction/i });
    const title = `${row.title} changed`;
    await form.getByLabel("Title").fill(title);
    const save = form.getByRole("button", { name: /^save/i });
    await save.click();

    const ask = page.getByRole("dialog", { name: "Confirm outside changes" });
    await expect(ask.getByText("Update “Dinner” on Splitwise")).toBeVisible();
    await expect(ask.getByRole("row", { name: /Arya/ })).toContainText("€15.00");
    const confirm = ask.getByRole("button", { name: "Update expense" });
    await expect(confirm).toBeInViewport({ ratio: 1 });

    // Declining sends nothing more and leaves the form as it was.
    await page.keyboard.press("Escape");
    await expect(ask).toBeHidden();
    await expect(form.getByLabel("Title")).toHaveValue(title);
    await expect(form.getByRole("alert")).toHaveCount(0);
    await expect(save).toBeFocused();
    expect(headers).toEqual(["ask"]);

    await save.click();
    await confirm.click();
    await expect(form).toBeHidden();
    expect(headers).toEqual(["ask", "ask", LIST.confirm_with]);
    await expect(page.getByRole("heading", { name: title }).first()).toBeVisible();
  });
}
