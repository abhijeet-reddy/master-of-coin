import type { ReactNode } from 'react';
import { CircleAlert, TriangleAlert } from 'lucide-react';
import { useReveal } from '@/lib/useReveal';
import styles from './SplitGroups.module.css';

interface NoticeProps {
  /** Lets the control it is about point at it. */
  id?: string;
  /** Scroll it into view: for the answer to a footer button. */
  reveal?: boolean;
  children: ReactNode;
}

/** Inline error in a dialog. */
export function Notice({ id, reveal = false, children }: NoticeProps) {
  const ref = useReveal<HTMLParagraphElement>(reveal);
  return (
    <p ref={ref} id={id} className={styles.notice} role="alert">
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
