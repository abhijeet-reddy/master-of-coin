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
  UpdateTransactionRequest,
} from '@/api/types';
import { toNumber } from '@/lib/format';
import { fromApiDateTime, isFuture, nowParts, toApiDateTime } from '../lib/datetime';
import { round2 } from '../lib/ledger';
import { atMostCents, positive } from './amounts';
import { notesField } from './notesField';
import {
  checkPayment,
  paymentDefaults,
  paymentFields,
  paymentShares,
  whoIsMissing,
  type PaymentValues,
} from './paymentForm';
import { checkParts, partDefaults, partFields, partRequests } from './partsForm';
import { checkSplits, splitFields } from './splitForm';

const DATE_RE = /^\d{4}-\d{2}-\d{2}$/;
const TIME_RE = /^\d{2}:\d{2}$/;
const money = (v: string) => v.trim() !== '' && Number.isFinite(Number(v)) && Number(v) >= 0;

export const txFormSchema = z
  .object({
    title: z.string().trim().max(255, 'Keep the title under 255 characters'),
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
    ...partFields,
    date: z.string().regex(DATE_RE, 'Date is required'),
    time: z.string().regex(TIME_RE, 'Time is required'),
    notes: notesField,
    split_enabled: z.boolean(),
    ...splitFields,
    ...paymentFields,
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
  // These two are said together with what is wrong in single fields, not after it.
  .refine((v) => !v.payment || !!v.payment_person_id, {
    path: ['payment_person_id'],
    error: (issue) => whoIsMissing((issue.input as PaymentValues).kind),
    when: () => true,
  })
  // A payment gets its title from the person, so asking for one first would be noise.
  .refine((v) => !!v.title.trim() || (v.payment && !v.payment_person_id), {
    path: ['title'],
    error: 'Title is required',
    when: () => true,
  })
  .superRefine((v, ctx) => {
    if (v.payer === 'self' && !v.account_id) {
      ctx.addIssue({
        code: 'custom',
        path: ['account_id'],
        message: v.payment ? 'Pick an account' : 'Pick the account it was paid from',
      });
    }
    if (v.payer === 'other' && !v.payer_person_id) {
      ctx.addIssue({ code: 'custom', path: ['payer_person_id'], message: 'Pick who paid' });
    }
    if (DATE_RE.test(v.date) && TIME_RE.test(v.time) && isFuture(v.date, v.time)) {
      ctx.addIssue({ code: 'custom', path: ['date'], message: 'Date cannot be in the future' });
    }
    if (v.payment) return checkPayment(v, ctx);
    if (v.payer === 'self' && v.split_enabled) {
      checkSplits(v, ctx);
    }
    // Only an edit has participants, so this is the amount for a new transaction too.
    if (v.parts_enabled) checkParts(effectiveAmount(v, true), v.parts, ctx);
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
  /** For duplicates: the source's account, only when the account picker offers it. */
  copyAccountId?: string;
  /** Opens on Payment, whatever the transaction is now. */
  asPayment?: boolean;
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
    parts_enabled: false,
    parts: [],
    ...nowParts(now),
    notes: '',
    split_enabled: false,
    split_group_id: '',
    splits: [],
    payment: false,
    payment_person_id: '',
    payment_several: false,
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
    payer_currency: tx.debt_metadata?.currency ?? src.baseCurrency,
    category_id: tx.category_id ?? '',
    parts_enabled: !!tx.parts?.length,
    parts: partDefaults(tx),
    notes: tx.notes ?? '',
  };
  const payment = paymentDefaults(tx, !!src.asPayment);
  const splits = debt
    ? []
    : (tx.splits ?? []).map((s) => ({ person_id: s.person_id, amount: abs(s.amount) }));
  const settles = { ...payment, splits: payment.payment_several ? splits : [] };
  // Duplicates copy the what, not the when, splits or participants. Whose balance a payment
  // settles is what it is.
  if (mode === TxFormMode.Duplicate) return payment.payment ? { ...shared, ...settles } : shared;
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
    ...(payment.payment ? { ...settles, split_enabled: false, split_group_id: '' } : {}),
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
export function effectiveAmount(
  v: Pick<TxFormValues, 'payer' | 'participants' | 'user_index' | 'amount'>,
  editing: boolean
): number {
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

export interface TxMarkPlan {
  kind: 'mark';
  id: string;
  body: UpdateTransactionRequest;
}

const paymentRequest = (v: TxFormValues) => ({
  payment: { person_id: v.payment_person_id },
  splits: paymentShares(v).map((s) => ({ person_id: s.person_id, amount: Number(s.amount) })),
});

/** Say that a transaction is a payment, and leave everything else about it alone. */
export const planMark = (v: TxFormValues, tx: Transaction): TxMarkPlan => ({
  kind: 'mark',
  id: tx.id,
  body: { ...paymentRequest(v), ...(tx.split_group_id ? { split_group_id: null } : {}) },
});

const opt = (s: string) => (s.trim() ? s.trim() : undefined);

/** Everything the submit needs to do, decided without side effects. */
export function planSubmit(v: TxFormValues, editing?: Transaction): TxSubmitPlan {
  const isEdit = !!editing;
  const size = effectiveAmount(v, isEdit);
  const amount = v.kind === 'income' ? size : -size;
  const date = toApiDateTime(v.date, v.time);
  // The parts have the categories. Turned off on a divided transaction, none are left.
  const parts = v.parts_enabled
    ? partRequests(v.parts, v.kind === 'income' ? 1 : -1)
    : editing?.parts?.length
      ? []
      : undefined;
  if (v.payment) {
    const body = {
      title: v.title.trim(),
      amount,
      date,
      account_id: v.account_id,
      notes: opt(v.notes),
      ...paymentRequest(v),
    };
    if (!editing) return { kind: 'create', body };
    // The category is not sent, so it is still there if this becomes an expense again.
    return {
      kind: 'update',
      id: editing.id,
      body: {
        ...body,
        ...(!body.notes && editing.notes ? { notes: '' } : {}),
        ...(editing.split_group_id ? { split_group_id: null } : {}),
        ...(editing.parts?.length ? { parts: [] } : {}),
      },
    };
  }
  const core = {
    title: v.title.trim(),
    amount,
    date,
    ...(v.parts_enabled ? {} : { category_id: opt(v.category_id) }),
    ...(parts ? { parts } : {}),
    notes: opt(v.notes),
  };
  // On an edit the server reads a missing field as "leave it alone", so an emptied one is
  // sent as empty (#324). Notes only when there were some: MOC pushes empty notes to the
  // split provider too, which would wipe what a friend wrote on an expense that has none here.
  const cleared = {
    ...(core.category_id || v.parts_enabled ? {} : { category_id: null }),
    ...(!core.notes && editing?.notes ? { notes: '' } : {}),
    ...(editing?.payment ? { payment: null } : {}),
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
