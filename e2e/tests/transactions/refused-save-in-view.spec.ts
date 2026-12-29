import { test, expect } from "../../fixtures/test-fixtures";
import { api } from "../../helpers/api";
import {
  createPerson,
  openLedger,
  rowButton,
  tag,
} from "../../helpers/transactions";

/**
 * A save the server refuses (#259). The message is the last thing in the form,
 * so in a form taller than the dialog it was added below the visible part.
 */

for (const { name, width, height } of [
  { name: "desktop", width: 1280, height: 900 },
  { name: "phone", width: 390, height: 844 },
  { name: "small phone", width: 320, height: 568 },
]) {
  test(`a refused save shows its message on a ${name} (#259)`, async ({
    authenticatedPage: page,
  }) => {
    const title = tag("Refused ");
    const payer = await createPerson(page, tag("Payer "));
    await api(page, "POST", "/debt-transactions", {
      payer_person_id: payer.id,
      title,
      amount: -30,
      date: new Date().toISOString(),
      total_cost: 90,
      // Two payers, so a changed total is refused instead of followed.
      expense_participants: [
        { name: "Abhi Reddy", paid_share: "10.00", owed_share: "30.00" },
        { name: "Arya Stark", paid_share: "80.00", owed_share: "35.00" },
        { name: "Bran Stark", paid_share: "0.00", owed_share: "15.00" },
        { name: "Cat Stark", paid_share: "0.00", owed_share: "10.00" },
      ],
    });
    await page.setViewportSize({ width, height });
    await openLedger(page, `q=${encodeURIComponent(title)}`);
    await rowButton(page, title).click();
    await page.getByRole("button", { name: "Edit" }).click();
    const d = page.getByRole("dialog", { name: "Edit transaction" });
    const save = d.getByRole("button", { name: "Save changes" });
    const alert = d.getByRole("alert");

    // The whole message, between the dialog's header and its footer.
    const expectInView = async () => {
      await expect(alert).toBeInViewport({ ratio: 1 });
      const [a, s] = [await alert.boundingBox(), await save.boundingBox()];
      expect(a!.y + a!.height).toBeLessThanOrEqual(s!.y);
    };

    await d.getByLabel("Owes").nth(1).fill("40");
    await save.click();
    await expect(alert).toHaveText(
      "Paid shares add up to 90.00, but the total cost is 95.00",
    );
    await expectInView();

    // Refused again after scrolling away: the new message is shown too.
    await d.getByLabel("Title").scrollIntoViewIfNeeded();
    await expect(alert).not.toBeInViewport({ ratio: 1 });
    await d.getByLabel("Title").fill(`${title} again`);
    await save.click();
    await expectInView();
  });
}
