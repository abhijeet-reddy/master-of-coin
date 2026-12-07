import type { ReactNode } from 'react';
import { CircleAlert, TriangleAlert } from 'lucide-react';
import styles from './SplitGroups.module.css';

/** Inline error in a dialog. */
export function Notice({ children }: { children: ReactNode }) {
  return (
    <p className={styles.notice} role="alert">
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
