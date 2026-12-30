import type { ReactNode } from 'react';
import { CircleAlert } from 'lucide-react';
import { useReveal } from '@/lib/useReveal';
import styles from './Categories.module.css';

/** Inline error in a dialog. `reveal` scrolls it into view when it appears. */
export function Notice({ reveal = false, children }: { reveal?: boolean; children: ReactNode }) {
  const ref = useReveal<HTMLParagraphElement>(reveal);
  return (
    <p ref={ref} className={styles.notice} role="alert">
      <CircleAlert aria-hidden />
      <span>{children}</span>
    </p>
  );
}
