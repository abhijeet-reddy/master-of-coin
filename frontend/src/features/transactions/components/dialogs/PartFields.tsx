import { useEffect } from 'react';
import { Plus, Trash2 } from 'lucide-react';
import { Controller, useFieldArray, useFormContext, useWatch } from 'react-hook-form';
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
import { blankPart, leftToAssign, restForLast } from '../../forms/partsForm';
import type { TxFormValues } from '../../forms/transactionForm';
import { useCategories } from '../../hooks/useTxQueries';
import { categoryOptions } from '../../lib/options';
import { FormAlert } from '../FormAlert';
import styles from './Dialogs.module.css';

/** The parts of a transaction divided between categories, and what is left to assign (#348). */
export function PartFields({ total, currency }: { total: number; currency: string }) {
  const { control, register, setValue, trigger, formState } = useFormContext<TxFormValues>();
  const { fields, append, remove } = useFieldArray({ control, name: 'parts' });
  const parts = useWatch({ control, name: 'parts' });
  const options = categoryOptions(useCategories().data);
  const { isSubmitted } = formState;
  const errs = formState.errors.parts;
  const arrayError = errs?.message ?? errs?.root?.message;
  const left = leftToAssign(total, parts);
  const rest = restForLast(total, parts);

  // "The parts add up to ..." belongs to the list, and the form only checks the field that was
  // typed in. So check the list whenever what is left, or the number of parts, changes.
  useEffect(() => {
    if (isSubmitted) void trigger('parts');
  }, [total, left, parts.length, isSubmitted, trigger]);

  return (
    <div className={styles.section} role="group" aria-label="Categories">
      <p className={styles.hint}>
        Budgets and reports count each part under its own category. The account still shows one
        transaction.
      </p>
      {fields.map((f, i) => (
        <div key={f.id} className={styles.catPart}>
          <Field label={`Category ${i + 1}`} required error={errs?.[i]?.category_id?.message}>
            <Controller
              control={control}
              name={`parts.${i}.category_id`}
              render={({ field }) => (
                <Combobox
                  ref={field.ref}
                  value={field.value || null}
                  onChange={(v) => field.onChange(v ?? '')}
                  options={options}
                  placeholder={f.uncategorised ? 'Uncategorised' : 'Pick a category'}
                  searchPlaceholder="Search categories"
                />
              )}
            />
          </Field>
          <Field label="Amount" required error={errs?.[i]?.amount?.message}>
            <Input numeric inputMode="decimal" {...register(`parts.${i}.amount`)} />
          </Field>
          <div className={styles.rowAction}>
            <IconButton
              label={`Remove part ${i + 1}`}
              icon={<Trash2 />}
              onClick={() => remove(i)}
            />
          </div>
          <Field label="Note" className={styles.catNote} error={errs?.[i]?.note?.message}>
            <Input autoComplete="off" {...register(`parts.${i}.note`)} />
          </Field>
        </div>
      ))}
      <div className={`${styles.sectionHead} ${styles.splitActions}`}>
        <Button size={ControlSize.Sm} icon={<Plus />} onClick={() => append(blankPart())}>
          Add part
        </Button>
        <Button
          size={ControlSize.Sm}
          variant={ButtonVariant.Ghost}
          disabled={rest === null}
          onClick={() =>
            setValue(`parts.${parts.length - 1}.amount`, rest ?? '', { shouldDirty: true })
          }
        >
          Put the rest in the last part
        </Button>
      </div>
      <dl className={styles.totals}>
        <dt>Amount</dt>
        <dd>
          <Money amount={total || 0} currency={currency} sign={SignDisplay.Never} />
        </dd>
        <dt>{left < 0 ? 'Over the amount by' : 'Left to assign'}</dt>
        <dd className={left === 0 ? undefined : styles.unsettled} aria-live="polite">
          <Money amount={Math.abs(left)} currency={currency} sign={SignDisplay.Never} />
        </dd>
      </dl>
      {arrayError ? <FormAlert reveal>{arrayError}</FormAlert> : null}
    </div>
  );
}
