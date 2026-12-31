import type { ReactNode } from 'react';
import * as RMenu from '@radix-ui/react-dropdown-menu';
import { Check } from 'lucide-react';
import { cx } from './cx';
import { MenuAlign, type SelectOption } from './types';
import controls from './controls.module.css';
import styles from './Menu.module.css';

export interface MenuProps {
  /** A single focusable element (Button or IconButton). */
  trigger: ReactNode;
  children: ReactNode;
  align?: MenuAlign;
  /** Accessible name of the menu itself. */
  label?: string;
}

export function Menu({ trigger, children, align = MenuAlign.End, label }: MenuProps) {
  return (
    <RMenu.Root modal={false}>
      <RMenu.Trigger asChild>{trigger}</RMenu.Trigger>
      <RMenu.Portal>
        <RMenu.Content
          className={cx(controls.popover, styles.menu)}
          align={align}
          sideOffset={4}
          aria-label={label}
        >
          {children}
        </RMenu.Content>
      </RMenu.Portal>
    </RMenu.Root>
  );
}

export interface MenuItemProps {
  children: ReactNode;
  onSelect: () => void;
  icon?: ReactNode;
  danger?: boolean;
  disabled?: boolean;
  /**
   * Why it can't be used now, shown under the label. The item stays reachable by keyboard,
   * unlike a `disabled` one, or nobody using one would find the reason.
   */
  blocked?: string | null;
}

export function MenuItem({ children, onSelect, icon, danger, disabled, blocked }: MenuItemProps) {
  return (
    <RMenu.Item
      className={cx(styles.item, danger && styles.danger, blocked && styles.blocked)}
      onSelect={(e) => (blocked ? e.preventDefault() : onSelect())}
      disabled={disabled}
      aria-disabled={disabled || !!blocked || undefined}
    >
      {icon}
      <span>
        {children}
        {blocked ? <span className={styles.reason}>{blocked}</span> : null}
      </span>
    </RMenu.Item>
  );
}

export interface MenuRadioGroupProps<V extends string> {
  value: V;
  onValueChange: (value: V) => void;
  options: ReadonlyArray<SelectOption<V>>;
}

/** One choice out of a few, the current one ticked. */
export function MenuRadioGroup<V extends string>({
  value,
  onValueChange,
  options,
}: MenuRadioGroupProps<V>) {
  return (
    <RMenu.RadioGroup value={value} onValueChange={(v) => onValueChange(v as V)}>
      {options.map((o) => (
        <RMenu.RadioItem
          key={o.value}
          value={o.value}
          disabled={o.disabled}
          className={cx(styles.item, styles.radio)}
        >
          <span className={styles.tick} aria-hidden>
            <RMenu.ItemIndicator>
              <Check />
            </RMenu.ItemIndicator>
          </span>
          <span>{o.label}</span>
          {o.hint ? <span className={styles.hint}>{o.hint}</span> : null}
        </RMenu.RadioItem>
      ))}
    </RMenu.RadioGroup>
  );
}

export function MenuSeparator() {
  return <RMenu.Separator className={styles.sep} />;
}

export function MenuLabel({ children }: { children: ReactNode }) {
  return <RMenu.Label className={styles.label}>{children}</RMenu.Label>;
}
