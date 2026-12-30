import {
  useLayoutEffect,
  useState,
  type ReactNode,
  type RefObject,
  type SyntheticEvent,
} from 'react';
import * as Popover from '@radix-ui/react-popover';
import { Command } from 'cmdk';
import { cx } from './cx';
import controls from './controls.module.css';
import styles from './Combobox.module.css';

const GAP = 4;

/** How far an element is outside the visible part of the screen, in px. */
function distanceOffScreen(el: HTMLElement, screen: VisualViewport): number {
  const { top, bottom } = el.getBoundingClientRect();
  return Math.max(0, top - (screen.offsetTop + screen.height), screen.offsetTop - bottom);
}

/**
 * The space between a trigger and its panel. A phone keyboard can cover the
 * trigger, and a panel right beside it would be covered too, so the space grows
 * until the panel starts at the edge of what is visible.
 */
function useTriggerGap(trigger: RefObject<HTMLElement | null>, open: boolean): number {
  const [gap, setGap] = useState(GAP);
  useLayoutEffect(() => {
    const screen = window.visualViewport;
    if (!open || !screen) return;
    const update = () => {
      if (trigger.current) setGap(GAP + distanceOffScreen(trigger.current, screen));
    };
    update();
    screen.addEventListener('resize', update);
    screen.addEventListener('scroll', update);
    return () => {
      screen.removeEventListener('resize', update);
      screen.removeEventListener('scroll', update);
    };
  }, [trigger, open]);
  return gap;
}

/**
 * An open dialog cancels every wheel and touch scroll outside itself, with a
 * listener on the document. The panel is rendered outside the dialog, so its
 * scrolls must not get that far.
 */
const keepFromScrollLock = (event: SyntheticEvent) => event.stopPropagation();

export interface PickerPanelProps {
  trigger: RefObject<HTMLElement | null>;
  open: boolean;
  /** The search box and the list. */
  children: ReactNode;
}

/** The panel Combobox and MultiCombobox open: a fixed search box over a list that scrolls. */
export function PickerPanel({ trigger, open, children }: PickerPanelProps) {
  const gap = useTriggerGap(trigger, open);
  return (
    <Popover.Portal>
      <Popover.Content
        className={cx(controls.popover, styles.panel)}
        align="start"
        sideOffset={gap}
        onWheel={keepFromScrollLock}
        onTouchMove={keepFromScrollLock}
      >
        <Command loop className={styles.command}>
          {children}
        </Command>
      </Popover.Content>
    </Popover.Portal>
  );
}
