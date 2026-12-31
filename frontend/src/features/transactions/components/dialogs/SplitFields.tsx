import { useEffect, useState } from 'react';
import { Link2, Plus, Trash2 } from 'lucide-react';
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
import type { SplitFormValues } from '../../forms/splitForm';
import { usePeople } from '../../hooks/useTxQueries';
import {
  groupOptions,
  unmappedMembers,
  useSplitGroups,
  useSplitProviders,
} from '@/features/split-groups';
// ⛔ `payerShare` is deliberately NOT imported any more. It has no production caller: the
// dialog shows `mine`, derived from the rows. It survives in `lib/ledger.ts` as the oracle the
// shared vector asserts against (`splitVector.test.ts`), the same arrangement as
// `equal_member_shares` on the Rust side -- a function kept because a fixture pins it, with the
// reason written down so nobody deletes it as dead or re-wires a component to it.
import { equalShares, type ShareMode } from '../../lib/importSplits';
import { equalGroupShares, equalSplits, round2 } from '../../lib/ledger';
import { personOptions } from '../../lib/options';
import type { Person } from '@/api/types';
import { SplitLinkDialog } from '@/features/people/components/SplitLinkDialog';
import { unlinkedPeople, unlinkedWarning } from '../../lib/splitLinks';
import { AlertKind } from '../alertKind';
import { FormAlert } from '../FormAlert';
import styles from './Dialogs.module.css';

/**
 * "N ways", pluralised.
 *
 * ⛔ Both call sites read `${n} ways` unconditionally, so a group with no members rendered
 * **"Splits 1 ways, including you"** -- found by a click-test, not by a test. One line, no
 * money, and it was offered to the owner as a ship-or-polish DECISION, which is the wrong
 * shape for a grammar bug: a decision costs his attention, and this costs a function.
 */
const ways = (n: number) => `${n} way${n === 1 ? '' : 's'}`;

const WORDS = {
  split: {
    intro: 'Split this transaction with others. Enter the amount each person owes.',
    each: 'Owes',
    others: "Others' share",
    mine: 'My share',
    yours: 'Your share is',
  },
  /** Money that came in: the people paid it, they don't owe it. */
  repayment: {
    intro: 'Money that came in counts as paid back. Enter how much of it came from each person.',
    each: 'Paid back',
    others: 'Paid back',
    mine: 'The rest is yours',
    yours: 'The rest is yours:',
  },
};

interface Props {
  currency: string;
  /**
   * A row of the import review (#367), which keeps the share mode because its amount can
   * change while this is closed. There, equal shares follow the amount and the number of
   * people until somebody types one, and money in is worded and divided as a repayment.
   */
  row?: { shareMode: ShareMode; onShareMode: (mode: ShareMode) => void };
}

/** "I paid, others owe me": one row per person with the amount they owe. */
export function SplitFields({ currency, row }: Props) {
  const { control, register, setValue, formState } = useFormContext<SplitFormValues>();
  const { fields, append, remove, replace } = useFieldArray({ control, name: 'splits' });
  const people = usePeople();
  const groups = useSplitGroups();
  const providers = useSplitProviders();
  const [kind, amount, splits, splitGroupId] = useWatch({
    control,
    name: ['kind', 'amount', 'splits', 'split_group_id'],
  });
  const total = Number(amount) || 0;
  const others = round2(splits.reduce((s, x) => s + (Number(x.amount) || 0), 0));
  const mine = round2(total - others);
  const errs = formState.errors.splits;
  const arrayError = errs?.message ?? errs?.root?.message;
  const options = personOptions(people.data);
  const groupChoices = groupOptions(groups.data);
  const pickedGroup = groups.data?.find((g) => g.id === splitGroupId);

  // What the sync will refuse, said before the save (#147). It judges the ROWS, not the
  // group's member list, because the rows are what the backend checks: removing an unlinked
  // member's row clears the warning. With no provider connected nothing syncs at all.
  const syncs = (providers.data?.length ?? 0) > 0;
  const personIds = splits.map((s) => s.person_id);
  const [connecting, setConnecting] = useState<Person | null>(null);
  const unlinked = syncs ? unlinkedPeople(personIds, people.data) : [];
  // Of money that came in, each provider gets the parts of its own people (#363).
  const isRepayment = kind === 'income';
  const words = row && isRepayment ? WORDS.repayment : WORDS.split;
  const othersSync =
    isRepayment && (people.data ?? []).some((p) => !!p.split_config && personIds.includes(p.id));
  // Linked, but not to the provider this group files under. People with no link at all are
  // named by the warning above instead.
  const onOtherProvider =
    !isRepayment &&
    !!pickedGroup?.config &&
    unmappedMembers(pickedGroup).some(
      (m) => personIds.includes(m.person_id) && !unlinked.some((p) => p.id === m.person_id)
    );

  // ⛔ EXPLICIT MODE, SET BY USER ACTIONS. NEVER INFERRED FROM A DIFF.
  //
  // Two earlier attempts asked "did the rows change?" — first a hand-rolled ref, then
  // react-hook-form's `dirtyFields` — and both produced money bugs: the ref was null on
  // reopening a saved transaction, and the dirty map read an emptied array as an edit.
  //
  // This is not that. `equal` becomes `manual` because the owner typed in a row, which is
  // an event on a specific control, not a state derived by comparing arrays. Picking a
  // group sets it back to `equal`.
  //
  // ⛔ THE INITIAL VALUE IS NOT ALWAYS `equal`, AND THAT WAS A MONEY BUG.
  //
  // It was `useState('equal')` unconditionally. On an EDIT, `txFormDefaults` loads the saved
  // `split_group_id` AND the saved rows, so `splitGroupId` was truthy and `fields.length` was
  // non-zero on the very first commit -- which satisfied the re-derive effect below and
  // overwrote stored shares with equal ones before the owner touched anything. Open a saved
  // 50/30/10 split of 90.00, fix a typo in the title, save: the rows went out as 22.50 each,
  // 27.50 misallocated, silently, with a 200.
  //
  // ⇒ Rows already present at mount can only have come from storage, so they are by
  // definition hand-set as far as this component knows: start in `manual`. `pickGroup` sets
  // `equal` explicitly, so re-deriving on an amount change after picking a group is
  // unaffected.
  //
  // ⛔ This is the backend's deleted "shares were set by hand" refusal, reborn in the client.
  // That deletion was justified as "nothing re-derives" -- true of the backend, false of the
  // client the backend now trusts. Guarded by `splitFields.test.tsx`, which MOUNTS this
  // component; no test rendered it when the bug was written.
  const [ownMode, setOwnMode] = useState<ShareMode>(() => (fields.length > 0 ? 'manual' : 'equal'));
  const shareMode = row?.shareMode ?? ownMode;
  const setShareMode = row?.onShareMode ?? setOwnMode;
  /** Equal shares of the total for this many people. */
  const divide = (count: number, grouped: boolean) =>
    row ? equalShares({ kind, amount }, count, grouped) : equalGroupShares(total, count);

  const splitEqually = () => {
    if (row) return setShareMode('equal');
    // ⛔ THIS IS A HAND SET, SO IT MUST SWITCH THE MODE. `setValue` fires no DOM event, so the
    // row inputs' `onInput` never ran and the mode stayed `equal` -- then the next amount
    // edit silently re-derived over the division the owner had just asked for. Click Split
    // equally on 100.01/3 to get 25.01/25.00/25.00, correct the amount to 100.02, and the
    // rows became 25.01 x3: an explicit action undone by an unrelated edit.
    //
    // ⇒ And it matters more because `equalSplits` is a DIFFERENT rule from
    // `equalGroupShares`: it leaves the remainder with the user, where the group rule leaves
    // the payer the least. Re-deriving over it does not just reset the figures, it swaps the
    // remainder convention.
    setShareMode('manual');
    equalSplits(total, fields.length).forEach((v, i) =>
      setValue(`splits.${i}.amount`, v, {
        shouldDirty: true,
        shouldValidate: formState.isSubmitted,
      })
    );
  };

  /**
   * Pick a group: replace the rows with its members and compute their shares.
   *
   * The rows come from the group's members, so the duplicate-person rule in
   * `transactionForm` cannot be tripped by a group pick.
   *
   * ⛔ THIS COMPONENT DOES THE SHARE ARITHMETIC. The block that used to sit here said the
   * opposite -- "the UI performs NO share arithmetic for groups, the server supplies the
   * figures" -- and it survived the 2026-12-12 ruling that moved the calculation here,
   * sitting directly above the `equalGroupShares` call that performs it. It also still cited
   * `formState.dirtyFields` as the edited-signal, which was deleted. Three false claims in
   * one block, in the file a reader opens first to learn who owns the division.
   *
   * ⇒ What is true: `equalGroupShares` divides in integer cents by `members + 1`, the payer
   * keeps the remainder and is never charged more than a member above the sub-euro floor
   * band, and whatever is in the rows is what gets submitted. The backend validates the
   * numbers and no longer derives any.
   *
   * ⇒ `setShareMode('equal')` below is what licenses the re-derive effect to track the
   * amount; it is set here because picking a group is an explicit request for equal shares.
   */
  const pickGroup = (id: string | null) => {
    const group = groups.data?.find((g) => g.id === id);
    const memberIds = group?.members?.map((m) => m.person_id) ?? [];

    // ⛔ A MEMBERLESS GROUP MUST NOT WIPE THE ROWS. THIS WAS `replace([])` AND IT DELETED
    // EVERY SPLIT ON A 200.
    //
    // `groupOptions` offers every group with no membership filter, so an empty group is one
    // click away. `replace([])` emptied the field array, and `planSubmit` sends `splits`
    // whenever the array exists -- `!![]` is `true` -- so `splits: []` went to the server,
    // every stored row became `doomed`, and they were deleted behind a `warn!` with a 200.
    // The sync records cascade with them, so the provider expense still bills everyone and
    // nothing in MOC points at it any more.
    //
    // ⇒ The one-click route to zero rows was closed by the backend's empty-group refusal,
    // which this change deleted. So it is closed here instead: picking a memberless group
    // records the LABEL and leaves the rows alone. The alert below tells the owner why
    // nothing happened to the shares.
    //
    // ⛔ And `planSubmit` must keep sending `[]` when the array is genuinely empty -- that is
    // how turning splitting off clears the rows deliberately. The fix belongs here, at the
    // point where an empty array is manufactured from a group pick, not at the submit.
    if (id && memberIds.length === 0) {
      setValue('split_group_id', id, { shouldDirty: true });
      return;
    }

    setValue('split_group_id', id ?? '', { shouldDirty: true });
    setShareMode('equal');
    if (memberIds.length === 0) {
      replace([]);
      return;
    }

    const shares = divide(memberIds.length, true);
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
  const groupSize = splitGroupId || row ? fields.length : 0;
  useEffect(() => {
    if (shareMode !== 'equal' || groupSize === 0) return;
    const shares = divide(groupSize, !!splitGroupId);
    shares.forEach((v, i) => setValue(`splits.${i}.amount`, v, { shouldDirty: true }));
    // `fields` is intentionally absent: this reacts to the TOTAL, not to row identity.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [total, kind, shareMode, groupSize]);

  return (
    <div className={styles.section}>
      {groupChoices.length > 0 ? (
        <Field
          label="Split group"
          hint={
            pickedGroup && (pickedGroup.members?.length ?? 0) > 0
              ? isRepayment && row
                ? 'Shared equally by its members'
                : `Splits ${ways(pickedGroup.split_ways)}, including you`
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
      {/* ⛔ Says why picking this group changed no shares. Without it, the picker appears to
          have done nothing at all, which reads as a broken dialog.

          ⛔ The promise is about FILING a split under the group (create, or an edit that changes
          the group), not about every save. It was once scoped to "a NEW split" because the
          update stranger check grandfathered every person who already held a row, so an edit
          that moved a saved split into a memberless group saved with a 200. Since #120 the
          update check grandfathers nobody when the group CHANGES, so that save is refused too.
          Re-saving under the SAME group still grandfathers departed members, which is why the
          copy does not say "saving will be refused". */}
      {pickedGroup && (pickedGroup.members?.length ?? 0) === 0 ? (
        <FormAlert>
          {pickedGroup.name} has no members yet, so there is nobody to split with. The shares below
          were left as they were. Filing a split under this group will be refused until the people
          in it are members. Add people to the group, or pick a different one.
        </FormAlert>
      ) : null}
      {onOtherProvider ? (
        <FormAlert>
          Some members of {pickedGroup.name} are not linked to the split provider, so syncing this
          transaction will be refused until they are.
        </FormAlert>
      ) : null}
      {/* ⛔ NO PREVIEW ENDPOINT. The rows below ARE the shares, computed here when the
          group was picked. The server used to compute a preview and the UI displayed it;
          the 12 Dec ruling reverses that, so there is nothing to fetch and nothing to be
          stale.

          ⛔ AND THIS FIGURE IS `mine`, NOT `payerShare(total, fields.length)`. It was the
          latter, which is the remainder of an EQUAL division and therefore ignores what is
          actually in the rows. On the saved 50/30/10 split of 90.00 the dialog said "Your
          share is 22.50" in this line and "My share 0.00" in the totals below it -- two
          different payer shares on screen at once, and the 22.50 was the false one: the
          members already take the whole 90.00. Found by browser-agent clicking the fixture,
          not by any test; no test renders this line.

          ⇒ `mine` is `total - others`, computed from the rows themselves, which is also
          exactly what the backend computes at push time (`payer_owed = abs_amount -
          total_split`). So this now agrees with the totals row AND with the provider.

          ⛔ THIS LINE DESCRIBES THE ROWS, NOT THE GROUP (#123). With a memberless group it
          read "Split 3 ways with Empty group" directly under "Empty group has no members
          yet, so there is nobody to split with": the rows were left as they were, so they
          are not a split WITH that group. ⇒ For a memberless group it counts the rows and
          leaves the "no members" fact to the warning above. */}
      {splitGroupId && fields.length > 0 ? (
        <p className={styles.hint}>
          Split {ways(fields.length + (words === WORDS.repayment ? 0 : 1))}
          {pickedGroup && (pickedGroup.members?.length ?? 0) === 0
            ? words === WORDS.repayment
              ? ''
              : ', including you'
            : ` with ${pickedGroup?.name ?? 'the group'}`}
          . {words.yours} <Money amount={mine} currency={currency} sign={SignDisplay.Never} />. Edit
          any row to change it.
        </p>
      ) : (
        <p className={styles.hint}>{words.intro}</p>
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
          <Field label={words.each} required error={errs?.[i]?.amount?.message}>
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
      {unlinked.length > 0 ? (
        <>
          <FormAlert kind={AlertKind.Warn}>{unlinkedWarning(unlinked, othersSync)}</FormAlert>
          <div className={styles.connect}>
            {unlinked.map((p) => (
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
        </>
      ) : null}
      {connecting ? (
        <SplitLinkDialog
          open
          onOpenChange={(open) => !open && setConnecting(null)}
          person={connecting}
        />
      ) : null}
      <div className={`${styles.sectionHead} ${styles.splitActions}`}>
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
          <dt>{words.others}</dt>
          <dd>
            <Money amount={others} currency={currency} sign={SignDisplay.Never} />
          </dd>
          <dt>{words.mine}</dt>
          <dd>
            <Money amount={mine} currency={currency} />
          </dd>
        </dl>
      ) : null}
      {arrayError ? <FormAlert>{arrayError}</FormAlert> : null}
    </div>
  );
}
