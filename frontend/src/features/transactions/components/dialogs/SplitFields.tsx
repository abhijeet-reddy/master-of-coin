import { useEffect, useRef } from 'react';
import { Plus, Trash2 } from 'lucide-react';
import { Controller, useFieldArray, useFormContext, useWatch } from 'react-hook-form';
import { Link } from 'react-router-dom';
import {
  Button,
  ButtonVariant,
  Combobox,
  ControlSize,
  Field,
  IconButton,
  Input,
  Money,
  SignDisplay,
} from '@/ui';
import type { TxFormValues } from '../../forms/transactionForm';
import { usePeople } from '../../hooks/useTxQueries';
import { groupOptions, useSplitGroups, wouldBlockSync } from '@/features/split-groups';
import { equalGroupShares, equalSplits, round2 } from '../../lib/ledger';
import { personOptions } from '../../lib/options';
import { FormAlert } from '../FormAlert';
import styles from './Dialogs.module.css';

/** "I paid, others owe me": one row per person with the amount they owe. */
export function SplitFields({ currency }: { currency: string }) {
  const { control, register, setValue, formState } = useFormContext<TxFormValues>();
  const { fields, append, remove, replace } = useFieldArray({ control, name: 'splits' });
  const people = usePeople();
  const groups = useSplitGroups();
  const [amount, splits, splitGroupId] = useWatch({
    control,
    name: ['amount', 'splits', 'split_group_id'],
  });
  const total = Number(amount) || 0;
  const others = round2(splits.reduce((s, x) => s + (Number(x.amount) || 0), 0));
  const mine = round2(total - others);
  const errs = formState.errors.splits;
  const arrayError = errs?.message ?? errs?.root?.message;
  const options = personOptions(people.data);
  const groupChoices = groupOptions(groups.data);
  const pickedGroup = groups.data?.find((g) => g.id === splitGroupId);

  const splitEqually = () => {
    equalSplits(total, fields.length).forEach((v, i) =>
      setValue(`splits.${i}.amount`, v, {
        shouldDirty: true,
        shouldValidate: formState.isSubmitted,
      })
    );
  };

  /**
   * Pick a group: replace the rows with its members and seed equal shares.
   *
   * The rows come from a Set of members, so the duplicate-person rule in
   * `transactionForm` cannot be tripped by a group pick. The seeded amounts are a
   * convenience only: the server re-derives them when `splits` is omitted and is the
   * authority on the division, which is by members PLUS you.
   */
  // The shares this component last seeded, so an amount change can tell derived rows
  // (safe to recompute) from hand-edited ones (must be left alone).
  const seeded = useRef<string[] | null>(null);

  const seedFrom = (group: { members: { person_id: string }[] }, amount: number) => {
    // equalGroupShares, not equalSplits: a group split must match what the server
    // derives, and equalSplits leaves the others a penny apart.
    const shares = equalGroupShares(amount, group.members.length);
    replace(group.members.map((m, i) => ({ person_id: m.person_id, amount: shares[i] ?? '' })));
    seeded.current = shares;
  };

  const pickGroup = (id: string | null) => {
    setValue('split_group_id', id ?? '', { shouldDirty: true });
    if (!id) {
      seeded.current = null;
      return;
    }
    const group = groups.data?.find((g) => g.id === id);
    if (!group) return;
    seedFrom(group, total);
  };

  // Re-seed when the AMOUNT changes while a group is picked.
  //
  // Without this, picking a group at 100.00 and then typing 400.00 left the rows at the
  // old shares and submitted cleanly, because the form only rejects shares summing to
  // MORE than the amount. The payer silently absorbed the whole difference.
  //
  // Only rows this component seeded are recomputed. Once the owner edits a share by
  // hand the current values no longer match what was seeded, and they are left alone,
  // which mirrors the server's own rule for when it will re-derive.
  useEffect(() => {
    if (!splitGroupId) return;
    const group = groups.data?.find((g) => g.id === splitGroupId);
    if (!group) return;
    const current = splits.map((s) => s.amount);
    const untouched =
      seeded.current !== null &&
      seeded.current.length === current.length &&
      seeded.current.every((value, i) => value === current[i]);
    if (!untouched) return;
    const next = equalGroupShares(total, group.members.length);
    if (next.length === current.length && next.every((value, i) => value === current[i])) return;
    seedFrom(group, total);
    // `splits` is deliberately not a dependency: it changes as a result of seeding.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [total, splitGroupId, groups.data]);

  return (
    <div className={styles.section}>
      {groupChoices.length > 0 ? (
        <Field
          label="Split group"
          hint={
            pickedGroup
              ? `Splits ${pickedGroup.split_ways} ways, including you`
              : 'Optional: use a saved group instead of picking people'
          }
        >
          <Combobox
            value={splitGroupId || null}
            onChange={pickGroup}
            options={groupChoices}
            placeholder="No group"
            searchPlaceholder="Search groups"
            clearable
          />
        </Field>
      ) : null}
      {pickedGroup && wouldBlockSync(pickedGroup) ? (
        <FormAlert>
          Some members of {pickedGroup.name} are not linked to the split provider, so
          syncing this transaction will be refused until they are.
        </FormAlert>
      ) : null}
      <p className={styles.hint}>
        Split this transaction with others. Enter the amount each person owes.
      </p>
      {people.data && people.data.length === 0 ? (
        <p className={styles.hint}>
          No people yet. <Link to="/people">Add someone on the People page</Link> first.
        </p>
      ) : null}
      {fields.map((f, i) => (
        <div key={f.id} className={styles.splitRow}>
          <Field label={`Person ${i + 1}`} required error={errs?.[i]?.person_id?.message}>
            <Controller
              control={control}
              name={`splits.${i}.person_id`}
              render={({ field }) => (
                <Combobox
                  value={field.value || null}
                  onChange={(v) => field.onChange(v ?? '')}
                  options={options}
                  placeholder="Pick a person"
                  searchPlaceholder="Search people"
                />
              )}
            />
          </Field>
          <Field label="Owes" required error={errs?.[i]?.amount?.message}>
            <Input numeric inputMode="decimal" {...register(`splits.${i}.amount`)} />
          </Field>
          <div className={styles.rowAction}>
            <IconButton
              label={`Remove person ${i + 1}`}
              icon={<Trash2 />}
              onClick={() => remove(i)}
            />
          </div>
        </div>
      ))}
      <div className={styles.sectionHead}>
        <Button
          size={ControlSize.Sm}
          icon={<Plus />}
          onClick={() => append({ person_id: '', amount: '' })}
          disabled={people.data?.length === 0}
        >
          Add person
        </Button>
        {fields.length > 0 ? (
          <Button
            size={ControlSize.Sm}
            variant={ButtonVariant.Ghost}
            onClick={splitEqually}
            disabled={!(total > 0)}
          >
            Split equally
          </Button>
        ) : null}
      </div>
      {fields.length > 0 ? (
        <dl className={styles.totals}>
          <dt>Total</dt>
          <dd>
            <Money amount={total} currency={currency} sign={SignDisplay.Never} />
          </dd>
          <dt>Others&apos; share</dt>
          <dd>
            <Money amount={others} currency={currency} sign={SignDisplay.Never} />
          </dd>
          <dt>My share</dt>
          <dd>
            <Money amount={mine} currency={currency} />
          </dd>
        </dl>
      ) : null}
      {arrayError ? <FormAlert>{arrayError}</FormAlert> : null}
    </div>
  );
}
