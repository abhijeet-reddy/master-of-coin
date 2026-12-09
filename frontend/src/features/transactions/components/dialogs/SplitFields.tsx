import { Fragment } from 'react';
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
import { useSplitGroupPreview } from '@/features/split-groups/hooks/useSplitGroupQueries';
import { equalSplits, round2 } from '../../lib/ledger';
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
  const preview = useSplitGroupPreview(splitGroupId || null, total);

  const pickGroup = (id: string | null) => {
    setValue('split_group_id', id ?? '', { shouldDirty: true });
    // Clear any rows: with a group set and no hand edits, the server derives them.
    replace([]);
  };

  // Copying the server's previewed figures into editable rows is how "equal shares by
  // default and editable afterwards" survives without the client computing anything.
  // Marking the array dirty is what makes `planSubmit` send `splits` at all.
  const adjustShares = () => {
    const rows = preview.data?.members ?? [];
    if (rows.length === 0) return;
    replace(rows.map((m) => ({ person_id: m.person_id, amount: m.amount })));
    setValue('splits', rows.map((m) => ({ person_id: m.person_id, amount: m.amount })), {
      shouldDirty: true,
    });
  };

  const showingPreview = !!splitGroupId && fields.length === 0;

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
      {showingPreview ? (
        <div>
          {preview.isPending && total > 0 ? (
            <p className={styles.hint}>Working out the shares...</p>
          ) : preview.error ? (
            <FormAlert>Could not work out the shares. Try again.</FormAlert>
          ) : preview.data ? (
            <>
              <dl className={styles.totals}>
                {preview.data.members.map((m) => (
                  <Fragment key={m.person_id}>
                    <dt>{m.person_name}</dt>
                    <dd>
                      <Money
                        amount={Number(m.amount)}
                        currency={currency}
                        sign={SignDisplay.Never}
                      />
                    </dd>
                  </Fragment>
                ))}
                <dt>Your share</dt>
                <dd>
                  <Money
                    amount={Number(preview.data.payer_amount)}
                    currency={currency}
                    sign={SignDisplay.Never}
                  />
                </dd>
              </dl>
              <p className={styles.hint}>
                Split {preview.data.split_ways} ways, worked out when you save.
              </p>
              <Button size={ControlSize.Sm} variant={ButtonVariant.Ghost} onClick={adjustShares}>
                Adjust shares
              </Button>
            </>
          ) : (
            <p className={styles.hint}>Enter an amount to see the shares.</p>
          )}
        </div>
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
      {(showingPreview ? [] : fields).map((f, i) => (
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
