import type { ReactNode } from 'react';
import { CircleAlert, Info } from 'lucide-react';
import { useReveal } from '@/lib/useReveal';
import styles from './Budgets.module.css';

/**
 * Inline message in a dialog: an error (role alert) or a note (role status).
 * `reveal` scrolls it into view when it appears.
 */
export function Notice({
  info = false,
  reveal = false,
  children,
}: {
  info?: boolean;
  reveal?: boolean;
  children: ReactNode;
}) {
  const Icon = info ? Info : CircleAlert;
  const ref = useReveal<HTMLParagraphElement>(reveal);
  return (
    <p
      ref={ref}
      className={`${styles.notice} ${info ? styles.info : ''}`}
      role={info ? 'status' : 'alert'}
    >
      <Icon aria-hidden />
      <span>{children}</span>
    </p>
  );
}
