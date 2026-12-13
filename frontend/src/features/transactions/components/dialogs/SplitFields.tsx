import { useEffect, useState } from 'react';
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
import { equalGroupShares, equalSplits, payerShare, round2 } from '../../lib/ledger';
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

  // ⛔ EXPLICIT MODE, SET BY USER ACTIONS. NEVER INFERRED FROM A DIFF.
  //
  // Two earlier attempts asked "did the rows change?" — first a hand-rolled ref, then
  // react-hook-form's `dirtyFields` — and both produced money bugs: the ref was null on
  // reopening a saved transaction, and the dirty map read an emptied array as an edit.
  //
  // This is not that. `equal` becomes `manual` because the owner typed in a row, which is
  // an event on a specific control, not a state derived by comparing arrays. Picking a
  // group sets it back to `equal`.
  const [shareMode, setShareMode] = useState<'equal' | 'manual'>('equal');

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
  // ---- The UI performs NO share arithmetic for groups ------------------------
  //
  // The owner's instruction is that all calculation happens on the backend and the
  // client only views it. So there is no local deriver here: the server supplies the
  // figures and this component displays them.
  //
  // That deleted a whole class of defect rather than fixing one. The old code carried
  // its own copy of the rule, the two drifted by a cent on about 1% of amounts, and
  // because seeded values are submitted verbatim the divergence was persisted. It also
  // tracked "has the user edited a share" by hand, in a ref that was null whenever an
  // existing transaction was opened, so editing the amount of a saved group split
  // silently kept the old shares and the payer absorbed the difference.
  //
  // Both are gone by construction: one implementation, and `formState.dirtyFields` is
  // the edited-signal instead of anything hand-rolled.
  // ⛔ PICKING A GROUP NOW FILLS THE ROWS. It used to `replace([])` and leave the server to
  // derive them, which is what the 2026-12-12 ruling reversed: the frontend calculates.
  //
  // That old line was also the cause of a money bug. With the dirty map subscribed,
  // `replace([])` wrote `dirtyFields.splits = []`, the submit gate tested `!!dirty?.splits`,
  // and `!![]` is true — so picking a group sent `splits: []` and the transaction billed
  // nobody. There is no gate any more: the rows exist, and they are always sent.
  const pickGroup = (id: string | null) => {
    setValue('split_group_id', id ?? '', { shouldDirty: true });
    setShareMode('equal');

    const group = groups.data?.find((g) => g.id === id);
    const memberIds = group?.members?.map((m) => m.person_id) ?? [];
    if (memberIds.length === 0) {
      replace([]);
      return;
    }

    const shares = equalGroupShares(total, memberIds.length);
    replace(memberIds.map((person_id, i) => ({ person_id, amount: shares[i] })));
  };

  // ⛔ RE-DERIVE ON AN AMOUNT CHANGE WHILE IN `equal` MODE.
  //
  // Without this, picking a group and then editing the amount leaves the rows on the old
  // total — and since the rows are now ALWAYS submitted, the payer silently absorbs the
  // difference. That is review 6's F4 reborn under the new shape, so it is closed here
  // rather than discovered later.
  //
  // `manual` skips it, which is why the mode has to be explicit: re-deriving over a hand
  // edit would be the opposite defect.
  const groupSize = splitGroupId ? fields.length : 0;
  useEffect(() => {
    if (shareMode !== 'equal' || groupSize === 0) return;
    const shares = equalGroupShares(total, groupSize);
    shares.forEach((v, i) => setValue(`splits.${i}.amount`, v, { shouldDirty: true }));
    // `fields` is intentionally absent: this reacts to the TOTAL, not to row identity.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [total, shareMode, groupSize]);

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
      {/* ⛔ NO PREVIEW ENDPOINT. The rows below ARE the shares, computed here when the
          group was picked. The server used to compute a preview and the UI displayed it;
          the 12 Dec ruling reverses that, so there is nothing to fetch and nothing to be
          stale. `payerShare` is the remainder and is display-only — the backend has no
          payer row and recomputes the same remainder when it pushes. */}
      {splitGroupId && fields.length > 0 ? (
        <p className={styles.hint}>
          Split {fields.length + 1} ways with {pickedGroup?.name ?? 'the group'}. Your share
          is <Money amount={Number(payerShare(total, fields.length))} currency={currency}
            sign={SignDisplay.Never} />
          . Edit any row to change it.
        </p>
      ) : (
        <p className={styles.hint}>
          Split this transaction with others. Enter the amount each person owes.
        </p>
      )}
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
            <Input
              numeric
              inputMode="decimal"
              {...register(`splits.${i}.amount`)}
              onInput={() => setShareMode('manual')}
            />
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
