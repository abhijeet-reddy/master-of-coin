/**
 * Transaction create / edit / duplicate form: schema, defaults and the pure
 * mapping from form values to API requests.
 */
import { z } from 'zod';
import type {
  CreateDebtTransactionRequest,
  CreateTransactionRequest,
  CurrencyCode,
  Transaction,
  UpdateExpenseDetailsRequest,
} from '@/api/types';
import { toNumber } from '@/lib/format';
import { fromApiDateTime, isFuture, nowParts, toApiDateTime } from '../lib/datetime';
import { round2 } from '../lib/ledger';

const DATE_RE = /^\d{4}-\d{2}-\d{2}$/;
const TIME_RE = /^\d{2}:\d{2}$/;
const positive = (v: string) => Number.isFinite(Number(v)) && Number(v) > 0;
/**
 * ⛔ NOT FINER THAN A CENT - CHECKED ON THE STRING, WITH NO FLOAT ARITHMETIC AT ALL.
 *
 * The backend refuses any amount finer than 2dp (`is_finer_than_cents`, exact `BigDecimal`),
 * and the form did not, so a user could type `0.126`, watch the dialog compute shares from
 * 12.6 cents, and discover on save that the amount was never storable. The two share
 * implementations also diverge in exactly that region (Rust truncates, TS rounds), so the
 * fix is to make the client's domain match the server's.
 *
 * ⛔ THE FIRST VERSION OF THIS CHECK WAS A MONEY BUG OF ITS OWN. It read
 * `Math.abs(cents - Math.round(cents)) < 1e-9` on `Number(v) * 100` -- an ABSOLUTE tolerance
 * against a value that scales. Above ~1.3e5 one ulp of the product exceeds 1e-9, so ordinary
 * two-decimal amounts were refused with "Amounts go to two decimal places":
 *
 *   131072.02 * 100 -> 13107201.999999998   REFUSED
 *   147356.23 * 100 -> 14735623.000000002   REFUSED
 *
 * Measured: **1,174,405 false rejections** over 0.01..200,000.00, the first at 131,072.02.
 * ⇒ And I had swept it -- over 0.01..200.00, where there are none -- then stated the result
 * without its domain. A tolerance that works at the scale you tested is not a tolerance.
 *
 * ⛔ AND THE STRING REPAIR SHIPPED TWO FALSE REFUSALS OF ITS OWN, THEN THE OBVIOUS FIX FOR
 * THOSE SHIPPED THREE MORE. Both were found by review, neither by me, and the sequence is the
 * reason this function now checks the VALUE THAT GOES OVER THE WIRE and nothing else:
 *
 * 1. Counting CHARACTERS after the point refused `1.500`, `5.000`, `25.000` -- anything a
 *    spreadsheet or a bank export has padded -- with "Amounts go to two decimal places", **a
 *    message untrue of the input**. The float version it replaced accepted all of them.
 * 2. Stripping trailing zeros fixed those and then refused `1e2`, `1.005e3` and `0x10`, whose
 *    values are 100, 1005 and 16. ⇒ **A predicate on the typed TEXT cannot be right, because
 *    the text is not what is validated.** `planSubmit` sends `Number(v)`.
 *
 * ⇒ So: parse, then ask whether the number survives a round-trip through two decimals. Exact
 * at every magnitude, nothing to tune, and it is the same question the server asks of the same
 * value. Non-numeric input defers to `positive`/`money`, which own that message.
 *
 * Measured on this version: **0 false refusals across all 20,000,000 two-decimal values from
 * 0.01 to 200,000.00**, and 0 disagreements against an independent wire-level oracle over
 * 500,000 randomised magnitudes spanning 1e-5..1e9. ⇒ The first attempt was cleared by a sweep
 * that stopped at 200.00; this one is swept past the band it would have had to cross.
 */
const atMostCents = (v: string) => {
  const n = Number(v);
  if (!Number.isFinite(n)) return true;
  return Number(n.toFixed(2)) === n;
};
const money = (v: string) => v.trim() !== '' && Number.isFinite(Number(v)) && Number(v) >= 0;

export const txFormSchema = z
  .object({
    title: z
      .string()
      .trim()
      .min(1, 'Title is required')
      .max(255, 'Keep the title under 255 characters'),
    amount: z
      .string()
      .trim()
      .refine(positive, 'Enter an amount above 0')
      .refine(atMostCents, 'Amounts go to two decimal places'),
    kind: z.enum(['expense', 'income']),
    payer: z.enum(['self', 'other']),
    account_id: z.string(),
    payer_person_id: z.string(),
    payer_currency: z.string(),
    category_id: z.string(),
    date: z.string().regex(DATE_RE, 'Date is required'),
    time: z.string().regex(TIME_RE, 'Time is required'),
    notes: z.string().max(2000, 'Keep notes under 2000 characters'),
    split_enabled: z.boolean(),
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
    participants: z.array(
      z.object({
        name: z.string().trim().min(1, 'Name is required'),
        external_user_id: z.string().optional(),
        paid_share: z.string().refine(money, 'Enter 0 or more'),
        owed_share: z.string().refine(money, 'Enter 0 or more'),
      })
    ),
    /** Index of the user in `participants`, or -1. */
    user_index: z.number().int(),
  })
  .superRefine((v, ctx) => {
    if (v.payer === 'self' && !v.account_id) {
      ctx.addIssue({
        code: 'custom',
        path: ['account_id'],
        message: 'Pick the account it was paid from',
      });
    }
    if (v.payer === 'other' && !v.payer_person_id) {
      ctx.addIssue({ code: 'custom', path: ['payer_person_id'], message: 'Pick who paid' });
    }
    if (DATE_RE.test(v.date) && TIME_RE.test(v.time) && isFuture(v.date, v.time)) {
      ctx.addIssue({ code: 'custom', path: ['date'], message: 'Date cannot be in the future' });
    }
    if (v.payer === 'self' && v.split_enabled) {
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
  });

export type TxFormValues = z.infer<typeof txFormSchema>;

export enum TxFormMode {
  Create = 'create',
  Edit = 'edit',
  Duplicate = 'duplicate',
}

export interface TxFormSource {
  mode: TxFormMode;
  /** The transaction being edited or duplicated. */
  tx?: Transaction;
  defaultAccountId?: string;
  /** The currency to preselect for "someone else paid" (the user's default). */
  baseCurrency: string;
  /** For duplicates of paid-by-others rows: the payer's currency. */
  sourceCurrency?: string;
  /** For duplicates: the source's account, only when the account picker offers it. */
  copyAccountId?: string;
}

const abs = (v: string) => String(Math.abs(toNumber(v)));

/** Match the user's participant by owed share equal to the transaction amount. */
export function findUserIndex(tx: Transaction): number {
  const target = Math.abs(toNumber(tx.amount));
  return (tx.debt_metadata?.expense_participants ?? []).findIndex(
    (p) => Math.abs(toNumber(p.owed_share) - target) < 0.01
  );
}

export function txFormDefaults(src: TxFormSource, now: Date = new Date()): TxFormValues {
  const { mode, tx } = src;
  const blank: TxFormValues = {
    title: '',
    amount: '',
    kind: 'expense',
    payer: 'self',
    account_id: src.defaultAccountId ?? '',
    payer_person_id: '',
    payer_currency: src.baseCurrency,
    category_id: '',
    ...nowParts(now),
    notes: '',
    split_enabled: false,
    split_group_id: '',
    splits: [],
    participants: [],
    user_index: -1,
  };
  if (!tx || mode === TxFormMode.Create) return blank;
  const debt = !!tx.debt_metadata;
  // A copy is a new transaction, so it must not land in an account the picker hides (#254).
  const accountId = mode === TxFormMode.Duplicate ? (src.copyAccountId ?? '') : tx.account_id;
  const shared = {
    ...blank,
    title: tx.title,
    amount: abs(tx.amount),
    kind: toNumber(tx.amount) >= 0 ? ('income' as const) : ('expense' as const),
    payer: debt ? ('other' as const) : ('self' as const),
    account_id: debt ? '' : accountId,
    payer_person_id: tx.debt_metadata?.payer_person_id ?? '',
    payer_currency: debt ? (src.sourceCurrency ?? src.baseCurrency) : src.baseCurrency,
    category_id: tx.category_id ?? '',
    notes: tx.notes ?? '',
  };
  // Duplicates copy the what, not the when, splits or participants.
  if (mode === TxFormMode.Duplicate) return shared;
  const splits = debt
    ? []
    : (tx.splits ?? []).map((s) => ({ person_id: s.person_id, amount: abs(s.amount) }));
  const participants = (tx.debt_metadata?.expense_participants ?? []).map((p) => ({
    name: p.name,
    external_user_id: p.external_user_id ?? undefined,
    paid_share: p.paid_share,
    owed_share: p.owed_share,
  }));
  return {
    ...shared,
    ...fromApiDateTime(tx.date),
    split_enabled: splits.length > 0,
    split_group_id: tx.split_group_id ?? '',
    splits,
    participants,
    user_index: participants.length ? findUserIndex(tx) : -1,
  };
}

/** Editing a paid-by-others row that carries the full expense breakdown. */
export const hasParticipants = (
  v: Pick<TxFormValues, 'payer' | 'participants'>,
  editing: boolean
) => editing && v.payer === 'other' && v.participants.length > 0;

/** With participants the amount is the user's owed share, not typed. */
export function effectiveAmount(v: TxFormValues, editing: boolean): number {
  if (hasParticipants(v, editing) && v.user_index >= 0 && v.participants[v.user_index]) {
    const share = Number(v.participants[v.user_index].owed_share);
    if (share > 0) return share;
  }
  return Number(v.amount);
}

export type TxSubmitPlan =
  | { kind: 'create'; body: CreateTransactionRequest }
  | { kind: 'createDebt'; body: CreateDebtTransactionRequest }
  | {
      kind: 'update';
      id: string;
      body: CreateTransactionRequest;
      metadata?: UpdateExpenseDetailsRequest;
    };

const opt = (s: string) => (s.trim() ? s.trim() : undefined);

/** Everything the submit needs to do, decided without side effects. */
export function planSubmit(v: TxFormValues, editing?: Transaction): TxSubmitPlan {
  const isEdit = !!editing;
  const size = effectiveAmount(v, isEdit);
  const amount = v.kind === 'income' ? size : -size;
  const date = toApiDateTime(v.date, v.time);
  const core = {
    title: v.title.trim(),
    amount,
    date,
    category_id: opt(v.category_id),
    notes: opt(v.notes),
  };
  // On an edit the server reads a missing field as "leave it alone", so an emptied one is
  // sent as empty (#324). Notes only when there were some: MOC pushes empty notes to the
  // split provider too, which would wipe what a friend wrote on an expense that has none here.
  const cleared = {
    ...(core.category_id ? {} : { category_id: null }),
    ...(!core.notes && editing?.notes ? { notes: '' } : {}),
  };
  if (v.payer === 'other') {
    if (editing) {
      const metadata = hasParticipants(v, true)
        ? {
            total_cost: round2(v.participants.reduce((s, p) => s + (Number(p.owed_share) || 0), 0)),
            expense_participants: v.participants.map((p) => ({
              name: p.name.trim(),
              external_user_id: p.external_user_id || undefined,
              paid_share: p.paid_share,
              owed_share: p.owed_share,
            })),
          }
        : undefined;
      return {
        kind: 'update',
        id: editing.id,
        body: { ...core, ...cleared, account_id: editing.account_id },
        metadata,
      };
    }
    return {
      kind: 'createDebt',
      body: {
        ...core,
        payer_person_id: v.payer_person_id,
        currency: v.payer_currency as CurrencyCode,
      },
    };
  }
  // ---- Who decides the shares --------------------------------------------------
  //
  // ⛔ THE CLIENT ALWAYS SENDS `splits`. THERE IS NO GATE.
  //
  // The owner ruled on 2026-12-12 that the frontend calculates and the backend validates,
  // so there is no "absent means derive" arm left on the server to trigger. That deletes
  // the question this code used to answer, and with it two money bugs:
  //
  //   - a hand-rolled `seeded` ref that was null whenever a saved transaction was
  //     reopened, so editing the amount resubmitted stale shares;
  //   - `formState.dirtyFields`, which is a lazy Proxy and read `{}` on a session's first
  //     submit — and once subscribed, read an emptied array as an edit, so picking a group
  //     sent `splits: []` and the transaction billed nobody.
  //
  // Three attempts to infer "did the owner edit this" produced two money bugs and one
  // near-miss. Nothing is inferred now: the rows exist and they go.
  const splits = !v.split_enabled
    ? isEdit
      ? []
      : undefined
    : v.splits.map((s) => ({ person_id: s.person_id, amount: Number(s.amount) }));

  // The group label follows the same asymmetry as splits above, and for the same
  // reason: on CREATE an empty picker means "omit the field", but on EDIT it has to
  // be an explicit null, because the server reads absent as "leave it alone". Sending
  // undefined on an edit would make clearing the group silently impossible.
  //
  // And turning splitting OFF must clear the group too. Hiding the split section left
  // `split_group_id` in form state, so saving an explicitly un-split transaction still
  // sent a group and the server derived a row per member and pushed to the provider.
  const keepGroup = v.split_enabled ? v.split_group_id : '';
  const splitGroupId = keepGroup || (isEdit ? null : undefined);
  const body: CreateTransactionRequest = {
    ...core,
    ...(isEdit ? cleared : {}),
    account_id: v.account_id,
    ...(splits ? { splits } : {}),
    ...(splitGroupId === undefined ? {} : { split_group_id: splitGroupId }),
  };
  return editing ? { kind: 'update', id: editing.id, body } : { kind: 'create', body };
}
