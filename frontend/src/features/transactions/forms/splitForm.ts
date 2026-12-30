/**
 * The people a transaction is split with: fields and rules. The transaction form and the
 * import review (#367) both use these, so a split is refused for the same reasons in both.
 */
import { z } from 'zod';
import { round2 } from '../lib/ledger';
import { atMostCents, positive } from './amounts';

export const splitFields = {
  /**
   * The saved group this split came from, or '' for a free-form split.
   *
   * ⛔ Both halves of what this used to say are now false. It read "the backend re-derives
   * them when `splits` is omitted, so this is a label plus a convenience, never the source
   * of truth": the backend re-derives nothing, and the rows next to this field ARE the
   * source of truth -- they are computed here and submitted verbatim.
   *
   * ⇒ What it is: a label recording which group was used, so the dialog can show it again
   * and the server can store it. The arithmetic is `lib/ledger.ts`.
   */
  split_group_id: z.string(),
  splits: z.array(
    z.object({
      person_id: z.string().min(1, 'Pick a person'),
      amount: z
        .string()
        .trim()
        .refine(positive, 'Enter a share above 0')
        .refine(atMostCents, 'Shares go to two decimal places'),
    })
  ),
};

interface SplitValues {
  amount: string;
  splits: { person_id: string; amount: string }[];
}

/** The rules that look at more than one field. */
export function checkSplits(v: SplitValues, ctx: z.RefinementCtx): void {
  const seen = new Set<string>();
  v.splits.forEach((s, i) => {
    if (s.person_id && seen.has(s.person_id)) {
      ctx.addIssue({
        code: 'custom',
        path: ['splits', i, 'person_id'],
        message: 'This person is already in the split',
      });
    }
    seen.add(s.person_id);
  });
  // ⛔ AN AMOUNT TOO SMALL TO SPLIT IS REFUSED HERE, NOT SILENTLY RESHAPED.
  //
  // Below the floor the equal-share rule gives every member 0.00 and leaves the whole
  // bill with the payer. Measured: that happens exactly when `cents < members` -- 66
  // combinations over 1..12 members and 1..400 cents, the largest being 11 cents.
  //
  // ⇒ The tempting fix was to drop the zero rows at submit. ⛔ That sends `splits: []`
  // WITH a group label, which is the group-labelled-zero-row state that `SplitFields`
  // and the wiring tests were just changed to prevent -- a second route into it, by a
  // different door.
  //
  // ⛔ AND THE JUSTIFICATION IS NARROWER THAN IT WAS WRITTEN. This said the invariant
  // worth keeping is "a group label implies rows exist" -- but NOTHING ENFORCES THAT.
  // Delete every row by hand and save, or `PUT {"split_group_id": X, "splits": []}`
  // directly, and you reach the same end state. The validator is silent on it.
  // ⇒ So what this refusal actually does is close the ONE route that reached it without
  // the owner choosing to: an arithmetic floor. The hand-edit route is deliberate and the
  // API route is a pre-existing gap, adjacent to #120. **Claiming an enforced invariant
  // when two other doors are open is the kind of comment this PR has been deleting.**
  //
  // ⇒ So the owner is told, and can raise the amount or turn splitting off (which clears
  // the label too). The arithmetic still "gives the payer the band"; that does not
  // require the stored shape to go empty.
  const cents = Math.round(Number(v.amount) * 100);
  if (positive(v.amount) && v.splits.length > 0 && cents < v.splits.length) {
    ctx.addIssue({
      code: 'custom',
      path: ['splits'],
      message: `${v.amount} cannot be split across ${v.splits.length} people; each share would be 0`,
    });
  }
  const others = v.splits.reduce((s, x) => s + (Number(x.amount) || 0), 0);
  if (positive(v.amount) && round2(others) > Number(v.amount)) {
    ctx.addIssue({
      code: 'custom',
      path: ['splits'],
      message: 'Shares cannot add up to more than the amount',
    });
  }
}

export const splitFormSchema = z
  .object({ kind: z.enum(['expense', 'income']), amount: z.string(), ...splitFields })
  .superRefine(checkSplits);

export type SplitFormValues = z.infer<typeof splitFormSchema>;
export type SplitShare = SplitFormValues['splits'][number];
