import type { ReactNode } from 'react';
import { CircleAlert, TriangleAlert } from 'lucide-react';
import styles from './SplitGroups.module.css';

/** Inline error in a dialog. `id` lets the control it is about point at it. */
export function Notice({ id, children }: { id?: string; children: ReactNode }) {
  return (
    <p id={id} className={styles.notice} role="alert">
      <CircleAlert aria-hidden />
      <span>{children}</span>
    </p>
  );
}

/** Inline warning: something that will block a sync but has not failed yet. */
export function Warning({ children }: { children: ReactNode }) {
  return (
    <p className={styles.warn}>
      <TriangleAlert aria-hidden />
      <span>{children}</span>
    </p>
  );
}
