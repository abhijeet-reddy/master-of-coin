import { useId } from 'react';
import { Plus, Trash2 } from 'lucide-react';
import { Controller, useFieldArray } from 'react-hook-form';
import { Link } from 'react-router-dom';
import type { SplitGroup } from '@/api/types';
import {
  Button,
  ButtonVariant,
  Combobox,
  ControlSize,
  Dialog,
  Field,
  IconButton,
  Input,
} from '@/ui';
import { personOptions } from '@/features/transactions/lib/options';
import { usePeople } from '../hooks/useSplitGroupQueries';
import { useSplitGroupForm } from '../hooks/useSplitGroupForm';
import { waysLabel } from '../lib/splitGroupModel';
import { Notice } from './Notice';
import styles from './SplitGroups.module.css';

interface Props {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  group?: SplitGroup;
}

/**
 * Add or edit a split group: a name and the people in it.
 *
 * The owner is NOT listed and must not be: they are an implicit member of every
 * group, which is why the hint says a group of N people splits N+1 ways.
 */
export function SplitGroupFormDialog({ open, onOpenChange, group }: Props) {
  const formId = useId();
  const f = useSplitGroupForm(group, () => onOpenChange(false));
  const { register, control, formState, watch } = f.form;
  const errors = formState.errors;
  const people = usePeople();
  const options = personOptions(people.data);

  const { fields, append, remove } = useFieldArray({
    control,
    // `person_ids` is an array of plain strings, so useFieldArray needs the
    // non-object form via a cast-free index access below.
    name: 'person_ids' as never,
  });
  const personIds = watch('person_ids');
  const ways = (personIds?.length ?? 0) + 1;

  return (
    <Dialog
      open={open}
      onOpenChange={(o) => !f.saving && onOpenChange(o)}
      title={f.creating ? 'Add group' : 'Edit group'}
      description={f.creating ? 'A set of people you split with regularly.' : undefined}
      footer={
        <>
          <Button onClick={() => onOpenChange(false)} disabled={f.saving}>
            Cancel
          </Button>
          <Button type="submit" form={formId} variant={ButtonVariant.Primary} loading={f.saving}>
            {f.creating ? 'Add group' : 'Save changes'}
          </Button>
        </>
      }
    >
      <form id={formId} className={styles.form} onSubmit={(e) => void f.submit(e)} noValidate>
        <Field label="Name" required error={errors.name?.message}>
          <Input autoComplete="off" placeholder="e.g. Thai Massaaaaa" {...register('name')} />
        </Field>

        <div>
          <p className={styles.hint}>
            People in this group. You are always included, so this group splits{' '}
            <strong>{waysLabel(ways)}</strong>.
          </p>
          {people.data && people.data.length === 0 ? (
            <p className={styles.hint}>
              No people yet. <Link to="/people">Add someone on the People page</Link> first.
            </p>
          ) : null}
        </div>

        <div className={styles.memberList}>
          {fields.map((field, i) => {
            const error = errors.person_ids?.[i]?.message;
            const errorId = `${formId}-${field.id}-error`;
            return (
              <div key={field.id} className={styles.memberRow}>
                <Controller
                  control={control}
                  name={`person_ids.${i}`}
                  render={({ field: inner }) => (
                    <Combobox
                      ref={inner.ref}
                      value={inner.value || null}
                      onChange={(v) => inner.onChange(v ?? '')}
                      options={options}
                      placeholder="Pick a person"
                      searchPlaceholder="Search people"
                      aria-label={`Member ${i + 1}`}
                      aria-invalid={!!error}
                      aria-describedby={error ? errorId : undefined}
                    />
                  )}
                />
                <IconButton
                  label={`Remove member ${i + 1}`}
                  icon={<Trash2 />}
                  onClick={() => remove(i)}
                />
                {error ? <Notice id={errorId}>{error}</Notice> : null}
              </div>
            );
          })}
        </div>

        <Button
          size={ControlSize.Sm}
          icon={<Plus />}
          onClick={() => append('' as never)}
          disabled={people.data?.length === 0}
        >
          Add member
        </Button>

        {errors.person_ids?.message ? <Notice>{errors.person_ids.message}</Notice> : null}
        {errors.root?.message ? <Notice>{errors.root.message}</Notice> : null}
      </form>
    </Dialog>
  );
}
