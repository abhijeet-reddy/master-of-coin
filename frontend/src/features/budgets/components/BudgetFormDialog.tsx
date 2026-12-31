import { useId, useMemo } from 'react';
import { Controller } from 'react-hook-form';
import type { Budget, BudgetRange } from '@/api/types';
import { usePreferences } from '@/lib/preferences';
import {
  Button,
  ButtonVariant,
  DatePicker,
  Dialog,
  ErrorState,
  Field,
  Input,
  MultiCombobox,
  Select,
  Skeleton,
  type SelectOption,
} from '@/ui';
import { PERIOD_OPTIONS } from '../forms/budgetForm';
import {
  useAccounts,
  useAccountsWithArchived,
  useBudgetRanges,
  useCategories,
} from '../hooks/useBudgetQueries';
import { useBudgetForm } from '../hooks/useBudgetForm';
import { missingIds, scopeOf } from '../lib/budgetScope';
import { currentRange } from '../lib/budgetsModel';
import { Notice } from './Notice';
import styles from './Budgets.module.css';

interface Props {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  budget?: Budget;
}

/** The budget modal, for create and edit. Editing waits for the ranges so it edits the right one. */
export function BudgetFormDialog({ open, onOpenChange, budget }: Props) {
  const ranges = useBudgetRanges(budget?.id);
  if (budget && !ranges.data) {
    return (
      <Dialog open={open} onOpenChange={onOpenChange} title={`Edit ${budget.name}`}>
        {ranges.error ? (
          <ErrorState
            compact
            error={ranges.error}
            title="Could not load this budget's ranges"
            onRetry={() => void ranges.refetch()}
          />
        ) : (
          <div aria-busy="true">
            <span className="sr-only">Loading</span>
            <Skeleton lines={6} height={14} />
          </div>
        )}
      </Dialog>
    );
  }
  const list = ranges.data ?? [];
  const range =
    list.find((r) => r.id === budget?.active_range?.id) ??
    (budget ? currentRange(list) : undefined);
  return <BudgetForm open={open} onOpenChange={onOpenChange} budget={budget} range={range} />;
}

function BudgetForm({ open, onOpenChange, budget, range }: Props & { range?: BudgetRange }) {
  const formId = useId();
  const { prefs } = usePreferences();
  const f = useBudgetForm(budget, range, () => onOpenChange(false));
  const { control, register, formState } = f.form;
  const errors = formState.errors;
  const categories = useCategories();
  const accounts = useAccounts();
  const allAccounts = useAccountsWithArchived(!!budget);

  const categoryOptions = useMemo<SelectOption[]>(() => {
    const opts: SelectOption[] = [];
    for (const c of categories.data ?? []) opts.push({ value: c.id, label: c.name });
    for (const id of missingIds(scopeOf(budget?.filters).categoryIds, categories.data))
      opts.push({ value: id, label: 'Deleted category' });
    return opts;
  }, [categories.data, budget]);

  const accountOptions = useMemo<SelectOption[]>(() => {
    const opts: SelectOption[] = [];
    for (const a of accounts.data ?? [])
      opts.push({ value: a.id, label: a.name, hint: String(a.currency) });
    // The picker never offers archived accounts, but keep the ones a budget already uses.
    const picked = scopeOf(budget?.filters).accountIds;
    const deleted = missingIds(picked, allAccounts.data);
    for (const id of missingIds(picked, accounts.data))
      opts.push({
        value: id,
        label: deleted.includes(id) ? 'Deleted account' : 'Archived account',
      });
    return opts;
  }, [accounts.data, allAccounts.data, budget]);

  const editingRange = !f.creating && !!range;
  return (
    <Dialog
      open={open}
      onOpenChange={(o) => !f.saving && onOpenChange(o)}
      title={f.creating ? 'Create budget' : 'Edit budget'}
      description={
        f.creating
          ? 'A spending limit for a period, on the categories you pick or on everything.'
          : undefined
      }
      footer={
        <>
          <Button onClick={() => onOpenChange(false)} disabled={f.saving}>
            Cancel
          </Button>
          <Button type="submit" form={formId} variant={ButtonVariant.Primary} loading={f.saving}>
            {f.creating ? 'Create budget' : 'Save changes'}
          </Button>
        </>
      }
    >
      <form id={formId} className={styles.form} onSubmit={(e) => void f.submit(e)} noValidate>
        <Field label="Name" required error={errors.name?.message}>
          <Input autoComplete="off" placeholder="e.g. Groceries" {...register('name')} />
        </Field>
        <div className={styles.two}>
          <Field
            label="Categories"
            required
            error={errors.categories?.message}
            hint="All spending leaves out categories excluded from analysis."
          >
            <Controller
              control={control}
              name="categories"
              render={({ field }) => (
                <MultiCombobox
                  value={field.value}
                  onChange={field.onChange}
                  options={categoryOptions}
                  allLabel="All spending"
                  searchPlaceholder="Search categories"
                />
              )}
            />
          </Field>
          <Field label="Accounts" required error={errors.accounts?.message}>
            <Controller
              control={control}
              name="accounts"
              render={({ field }) => (
                <MultiCombobox
                  value={field.value}
                  onChange={field.onChange}
                  options={accountOptions}
                  allLabel="Any account"
                  searchPlaceholder="Search accounts"
                />
              )}
            />
          </Field>
        </div>
        <div className={styles.two}>
          <Field label="Period" required error={errors.period?.message}>
            <Controller
              control={control}
              name="period"
              render={({ field }) => (
                <Select
                  value={field.value}
                  onValueChange={field.onChange}
                  options={PERIOD_OPTIONS}
                />
              )}
            />
          </Field>
          <Field label="Limit" required error={errors.limit_amount?.message}>
            <Input
              numeric
              leading={prefs.default_currency}
              inputMode="decimal"
              placeholder="250.00"
              {...register('limit_amount')}
            />
          </Field>
        </div>
        <Field
          label="Starts"
          required
          error={errors.start_date?.message}
          hint={
            editingRange
              ? 'Limit, period and start apply to the current range. Earlier ranges are on the budget page.'
              : f.creating
                ? undefined
                : 'No range covers today; saving adds one from this date.'
          }
        >
          <Controller
            control={control}
            name="start_date"
            render={({ field }) => (
              <DatePicker
                value={field.value || null}
                onChange={(v) => field.onChange(v ?? '')}
                required
              />
            )}
          />
        </Field>
        {errors.root?.message ? <Notice reveal>{errors.root.message}</Notice> : null}
      </form>
    </Dialog>
  );
}
