import { useEffect, useRef, useState, type ReactNode } from 'react';
import { ArrowRight, Check, Link2, Plus, Trash2, UserPlus } from 'lucide-react';
import { Controller, useFieldArray, useFormContext, useWatch } from 'react-hook-form';
import type { Person, Transaction } from '@/api/types';
import { SplitLinkDialog } from '@/features/people/components/SplitLinkDialog';
import { useSplitProviders } from '@/features/people/hooks/usePeopleQueries';
import { usePreferences } from '@/lib/preferences';
import { txCurrency } from '@/lib/txCurrency';
import { Button, Combobox, ControlSize, Field, IconButton, Input, Money, SignDisplay } from '@/ui';
import { positive } from '../../forms/amounts';
import {
  balanceAfter,
  balanceBefore,
  fromCents,
  paymentShares,
  paymentTitle,
  personInTitle,
  toCents,
  toSettle,
} from '../../forms/paymentForm';
import type { TxFormValues } from '../../forms/transactionForm';
import { useAccountsInUse, usePeople } from '../../hooks/useTxQueries';
import { listNames } from '../../lib/linkChoices';
import { unlinkedPeople } from '../../lib/splitLinks';
import { Segmented } from '../Segmented';
import dialogs from './Dialogs.module.css';
import styles from './Payment.module.css';

const DIRECTIONS = [
  { value: 'income', label: 'They paid me' },
  { value: 'expense', label: 'I paid them' },
] as const;

/** Set the title a payment gets by itself, unless the user wrote another one. */
function useAutoTitle() {
  const { getValues, setValue, formState } = useFormContext<TxFormValues>();
  const { data: people } = usePeople();
  const named = (id: string) => people?.find((p) => p.id === id)?.name;
  return (kind: TxFormValues['kind'], personId: string) => {
    const now = getValues();
    const own = paymentTitle(now.kind, named(now.payment_person_id));
    if (now.title.trim() && now.title !== own) return;
    setValue('title', paymentTitle(kind, named(personId)), {
      shouldDirty: true,
      shouldValidate: formState.isSubmitted,
    });
  };
}

/** Beside the Type picker, in place of "Who paid?" between the user and a payer. */
export function PaymentDirection() {
  const { control, getValues } = useFormContext<TxFormValues>();
  const autoTitle = useAutoTitle();
  return (
    <Controller
      control={control}
      name="kind"
      render={({ field }) => (
        <Segmented
          legend="Who paid?"
          value={field.value}
          options={DIRECTIONS}
          onChange={(kind) => {
            autoTitle(kind, getValues('payment_person_id'));
            field.onChange(kind);
          }}
        />
      )}
    />
  );
}

/**
 * Who sent or received the money and whose balance it settles (#364). `mark`: it is for a
 * transaction that is there already, so only the person is asked for.
 */
export function PaymentFields({
  tx,
  currency,
  account,
  mark = false,
}: {
  tx?: Transaction;
  currency: string;
  /** The account picker, which goes above whose balance it settles. */
  account?: ReactNode;
  mark?: boolean;
}) {
  const { control, register, setValue, getValues, formState } = useFormContext<TxFormValues>();
  const { fields, append, remove, replace } = useFieldArray({ control, name: 'splits' });
  const v = useWatch({ control }) as TxFormValues;
  const { fmt } = usePreferences();
  const { data: people } = usePeople();
  const accounts = useAccountsInUse(tx ? [tx.account_id] : []);
  const autoTitle = useAutoTitle();

  const { kind, payment_person_id: from, payment_several: several } = v;
  const into = kind === 'income';
  const total = toCents(v.amount);
  const tried = formState.isSubmitted;
  const errs = formState.errors.splits;
  const byId = (id: string) => people?.find((p) => p.id === id);
  const sender = byId(from)?.name ?? '';

  const savedCurrency =
    tx && txCurrency(tx, (id) => accounts.find((a) => a.id === id)?.currency as string | undefined);
  const saved = tx && savedCurrency ? { tx, currency: savedCurrency } : undefined;
  const before = (id: string) => balanceBefore(byId(id), currency, saved);
  const after = (id: string, cents: number) => balanceAfter(before(id), kind, cents);
  const open = (id: string) => toSettle(before(id), kind);

  const checked = { shouldDirty: true, shouldValidate: tried };

  const pickFrom = (id: string) => {
    autoTitle(kind, id);
    setValue('payment_person_id', id, checked);
    // A filled amount is never replaced.
    if (id && !mark && !toCents(getValues('amount')) && open(id))
      setValue('amount', fromCents(open(id)), checked);
    // Already the only one it settles: that is a payment for themselves.
    if (several && v.splits.length === 1 && v.splits[0].person_id === id) onlySender();
  };
  const onlySender = () => {
    setValue('payment_several', false, { shouldDirty: true });
    replace([]);
  };

  const divide = () => {
    const theirs = total ? Math.min(open(from), total) : open(from);
    const rest = Math.max(total - theirs, 0);
    setValue('payment_several', true, { shouldDirty: true });
    replace([
      ...(theirs ? [{ person_id: from, amount: fromCents(theirs) }] : []),
      { person_id: '', amount: rest ? fromCents(rest) : '' },
    ]);
  };
  const pickRow = (i: number, id: string) => {
    const others = v.splits.reduce((sum, s, j) => (j === i ? sum : sum + toCents(s.amount)), 0);
    const left = Math.max(total - others, 0);
    const suggested = Math.min(open(id), left) || left;
    setValue(`splits.${i}.person_id`, id, checked);
    if (id) setValue(`splits.${i}.amount`, suggested ? fromCents(suggested) : '', checked);
  };
  const removeRow = (i: number) => {
    const rest = v.splits.filter((_, j) => j !== i);
    if (!rest.length || (rest.length === 1 && rest[0].person_id === from)) return onlySender();
    remove(i);
  };

  /** Whoever has something to settle comes first. */
  const options = (except: readonly string[] = []) =>
    (people ?? [])
      .filter((p) => !except.includes(p.id))
      .sort((a, b) => open(b.id) - open(a.id) || a.name.localeCompare(b.name))
      .map((p) => ({ value: p.id, label: p.name, hint: balanceText(before(p.id)) }));
  const balanceText = (net: number) => {
    if (!net) return 'settled';
    const money = fmt.money(Math.abs(net) / 100, currency);
    return net > 0 ? `owes you ${money}` : `you owe ${money}`;
  };

  const shares = paymentShares(v);
  const assigned = shares.reduce((sum, s) => sum + toCents(s.amount), 0);
  const settled = shares.flatMap((s) => byId(s.person_id)?.name ?? []);
  const beyond = !several && open(from) > 0 ? total - open(from) : 0;

  const only = several && v.splits.length === 1 ? byId(v.splits[0].person_id) : undefined;
  const named = !from && mark ? personInTitle(v.title, people) : null;
  const offer = from ? null : (named ?? only);

  return (
    <>
      <div className={mark ? undefined : dialogs.two}>
        <Field
          label={into ? 'From' : 'To'}
          required
          error={formState.errors.payment_person_id?.message}
        >
          <Controller
            control={control}
            name="payment_person_id"
            render={({ field }) => (
              <Combobox
                ref={field.ref}
                value={field.value || null}
                onChange={(id) => pickFrom(id ?? '')}
                options={options()}
                placeholder="Pick a person"
                searchPlaceholder="Search people"
              />
            )}
          />
        </Field>
        {mark ? null : (
          <Field label="Amount" required error={formState.errors.amount?.message}>
            <Input numeric inputMode="decimal" leading={currency} {...register('amount')} />
          </Field>
        )}
      </div>
      {offer ? (
        <div className={styles.guess}>
          <span>
            {named ? `The title mentions ${offer.name}.` : `It settles ${offer.name}'s balance.`}
          </span>
          <Button size={ControlSize.Sm} onClick={() => pickFrom(offer.id)}>
            Use {offer.name}
          </Button>
        </div>
      ) : null}
      {account}

      {!people || (!from && !several) ? null : !several ? (
        <section className={dialogs.section} aria-label="Whose balance this settles">
          <p className={styles.head}>
            Settles <b>{sender}</b>
          </p>
          <BalanceChange
            name={sender}
            before={before(from)}
            after={after(from, total)}
            currency={currency}
          />
          {beyond > 0 ? (
            <p className={dialogs.hint}>
              {fmt.money(beyond / 100, currency)} more than{' '}
              {into ? `${sender} owes you` : `you owe ${sender}`}.
            </p>
          ) : null}
          <Button
            size={ControlSize.Sm}
            icon={<UserPlus />}
            className={styles.start}
            onClick={divide}
          >
            Someone else, or several
          </Button>
        </section>
      ) : (
        <section className={dialogs.section} aria-label="Whose balances this settles">
          <p className={styles.head}>Settles</p>
          {fields.map((f, i) => {
            const row = v.splits[i] ?? f;
            const cents = toCents(row.amount);
            return (
              <div key={f.id} className={styles.row}>
                <Field label={`Person ${i + 1}`} required error={errs?.[i]?.person_id?.message}>
                  <Controller
                    control={control}
                    name={`splits.${i}.person_id`}
                    render={({ field }) => (
                      <Combobox
                        ref={field.ref}
                        value={field.value || null}
                        onChange={(id) => pickRow(i, id ?? '')}
                        options={options(
                          v.splits.filter((_, j) => j !== i).map((s) => s.person_id)
                        )}
                        placeholder="Pick a person"
                        searchPlaceholder="Search people"
                      />
                    )}
                  />
                </Field>
                <Field
                  label="Amount"
                  required
                  error={
                    errs?.[i]?.amount
                      ? positive(row.amount)
                        ? errs[i]?.amount?.message
                        : 'Above 0'
                      : undefined
                  }
                >
                  <Input numeric inputMode="decimal" {...register(`splits.${i}.amount`)} />
                </Field>
                <div className={dialogs.rowAction}>
                  <IconButton
                    label={`Remove person ${i + 1}`}
                    icon={<Trash2 />}
                    onClick={() => removeRow(i)}
                  />
                </div>
                {row.person_id ? (
                  <p className={styles.line}>
                    <BalanceWord net={before(row.person_id)} currency={currency} />
                    <ArrowRight aria-hidden />
                    <span className="sr-only">after this payment: </span>
                    <span key={after(row.person_id, cents)} className={styles.fresh}>
                      <BalanceWord net={after(row.person_id, cents)} currency={currency} />
                    </span>
                  </p>
                ) : null}
              </div>
            );
          })}
          <Button
            size={ControlSize.Sm}
            icon={<Plus />}
            className={styles.start}
            onClick={() =>
              append({
                person_id: '',
                amount: total > assigned ? fromCents(total - assigned) : '',
              })
            }
          >
            Add person
          </Button>
          <Assigned
            total={total}
            assigned={assigned}
            currency={currency}
            refusals={(errs?.message ?? errs?.root?.message) ? formState.submitCount : 0}
            tried={tried}
          />
          {sender && settled.length && !shares.some((s) => s.person_id === from) ? (
            <p className={dialogs.hint}>
              {sender} {into ? 'sent' : 'received'} the money, and only{' '}
              {listNames(settled.map((name) => `${name}'s`))}{' '}
              {settled.length > 1 ? 'balances change' : 'balance changes'}.
            </p>
          ) : null}
        </section>
      )}

      <Unlinked personIds={shares.map((s) => s.person_id)} people={people} />
    </>
  );
}

function BalanceWord({ net, currency }: { net: number; currency: string }) {
  if (!net)
    return (
      <span className={styles.settled}>
        <Check aria-hidden />
        settled
      </span>
    );
  return (
    <span>
      {net > 0 ? 'owes you ' : 'you owe '}
      <Money
        amount={Math.abs(net) / 100}
        currency={currency}
        sign={SignDisplay.Never}
        converted={null}
      />
    </span>
  );
}

/** One person: both balances, large enough to check at a glance. */
function BalanceChange(props: { name: string; before: number; after: number; currency: string }) {
  const { name, before, after, currency } = props;
  return (
    <div className={styles.change} role="group" aria-label={`${name}, balance in ${currency}`}>
      <div>
        <span className={styles.kicker}>Before</span>
        <BalanceWord net={before} currency={currency} />
      </div>
      <ArrowRight aria-hidden />
      <div>
        <span className={styles.kicker}>After</span>
        <span key={after} className={styles.fresh}>
          <BalanceWord net={after} currency={currency} />
        </span>
      </div>
    </div>
  );
}

/** How much of the payment has somebody's name on it. */
function Assigned(props: {
  total: number;
  assigned: number;
  currency: string;
  tried: boolean;
  /** Goes up with each save refused because of this, which brings it back into view. */
  refusals: number;
}) {
  const { total, assigned, currency, tried, refusals } = props;
  const { fmt } = usePreferences();
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (refusals) ref.current?.scrollIntoView({ block: 'nearest' });
  }, [refusals]);

  const money = (cents: number) => fmt.money(cents / 100, currency);
  const left = total - assigned;
  const done = left === 0 && total > 0;
  const state = done ? 'done' : tried || left < 0 ? 'crit' : 'open';
  return (
    <div ref={ref} className={styles.assigned} data-state={state}>
      <div className={styles.bar} aria-hidden>
        <span style={{ transform: `scaleX(${total ? Math.min(assigned / total, 1) : 0})` }} />
      </div>
      <p role="status">
        <span>
          {money(assigned)} of {money(total)} assigned
        </span>
        {done ? (
          <b>
            <Check aria-hidden /> All assigned
          </b>
        ) : left ? (
          <b>{left > 0 ? `${money(left)} left to assign` : `${money(-left)} too much`}</b>
        ) : null}
      </p>
    </div>
  );
}

/** Their part is saved here and never sent, so it says so and offers the way out. */
function Unlinked(props: { personIds: readonly string[]; people: readonly Person[] | undefined }) {
  const providers = useSplitProviders();
  const [connecting, setConnecting] = useState<Person | null>(null);
  const people = providers.data?.length ? unlinkedPeople(props.personIds, props.people) : [];
  const one = people.length === 1;
  return (
    <>
      {people.length ? (
        <div className={styles.unlinked}>
          <p>
            {listNames(people.map((p) => p.name))} {one ? "isn't" : "aren't"} on Splitwise or
            SplitPro, so {one ? 'that part stays' : 'those parts stay'} in MOC only.
          </p>
          {people.map((p) => (
            <Button
              key={p.id}
              size={ControlSize.Sm}
              icon={<Link2 />}
              onClick={() => setConnecting(p)}
            >
              Connect {p.name}
            </Button>
          ))}
        </div>
      ) : null}
      {connecting ? (
        <SplitLinkDialog
          open
          onOpenChange={(open) => !open && setConnecting(null)}
          person={connecting}
        />
      ) : null}
    </>
  );
}
