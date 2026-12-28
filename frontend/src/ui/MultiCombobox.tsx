import { useState } from 'react';
import * as Popover from '@radix-ui/react-popover';
import { Command } from 'cmdk';
import { Check, ChevronDown, Search } from 'lucide-react';
import { cx } from './cx';
import { useFieldControl } from './fieldContext';
import type { SelectOption } from './types';
import controls from './controls.module.css';
import styles from './Combobox.module.css';

export interface MultiComboboxProps<V extends string> {
  /** Empty means no narrowing, shown as `allLabel`. */
  value: ReadonlyArray<V>;
  onChange: (value: V[]) => void;
  options: ReadonlyArray<SelectOption<V>>;
  /** The first row, which clears the selection, and the trigger text when nothing is picked. */
  allLabel: string;
  searchPlaceholder?: string;
  emptyText?: string;
  disabled?: boolean;
  'aria-label'?: string;
}

/** Type-ahead picker for any number of options. Stays open while picking. */
export function MultiCombobox<V extends string>({
  value,
  onChange,
  options,
  allLabel,
  searchPlaceholder = 'Search',
  emptyText = 'No matches',
  disabled,
  ...rest
}: MultiComboboxProps<V>) {
  const [open, setOpen] = useState(false);
  const a11y = useFieldControl({});
  const labels = options.filter((o) => value.includes(o.value)).map((o) => o.label);

  const toggle = (v: V) =>
    onChange(value.includes(v) ? value.filter((x) => x !== v) : [...value, v]);

  return (
    <Popover.Root open={open} onOpenChange={setOpen}>
      <Popover.Trigger
        {...a11y}
        role="combobox"
        aria-expanded={open}
        aria-label={rest['aria-label']}
        disabled={disabled}
        className={controls.control}
      >
        <span className={controls.value}>
          {value.length === 0 ? allLabel : labels.join(', ') || `${value.length} selected`}
        </span>
        {/* The names can be cut short, so say how many there are. */}
        {value.length > 1 ? (
          <span aria-hidden className={styles.count}>
            {value.length}
          </span>
        ) : null}
        <ChevronDown aria-hidden className={controls.chevron} />
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Content
          className={cx(controls.popover, styles.panel)}
          align="start"
          sideOffset={4}
        >
          <Command loop>
            <div className={styles.search}>
              <Search aria-hidden />
              <Command.Input
                className={styles.searchInput}
                placeholder={searchPlaceholder}
                aria-label={searchPlaceholder}
              />
            </div>
            <Command.List className={styles.list} aria-multiselectable>
              <Command.Empty className={styles.empty}>{emptyText}</Command.Empty>
              <Row
                id="__all"
                label={allLabel}
                checked={value.length === 0}
                onSelect={() => onChange([])}
              />
              {options.map((o) => (
                <Row
                  key={o.value}
                  id={o.value}
                  label={o.label}
                  hint={o.hint}
                  disabled={o.disabled}
                  checked={value.includes(o.value)}
                  onSelect={() => toggle(o.value)}
                />
              ))}
            </Command.List>
          </Command>
        </Popover.Content>
      </Popover.Portal>
    </Popover.Root>
  );
}

interface RowProps {
  id: string;
  label: string;
  hint?: string;
  disabled?: boolean;
  checked: boolean;
  onSelect: () => void;
}

/** cmdk uses aria-selected for the highlighted row, so what is picked goes in aria-checked. */
function Row({ id, label, hint, disabled, checked, onSelect }: RowProps) {
  return (
    <Command.Item
      value={`${label} ${id}`}
      disabled={disabled}
      aria-checked={checked}
      className={controls.option}
      onSelect={onSelect}
    >
      <span aria-hidden className={styles.tick} data-checked={checked}>
        {checked ? <Check /> : null}
      </span>
      <span>{label}</span>
      {hint ? <span className={controls.optionHint}>{hint}</span> : null}
    </Command.Item>
  );
}
