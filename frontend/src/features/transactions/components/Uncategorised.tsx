import { TriangleAlert } from 'lucide-react';
import { UNCATEGORISED_NAME } from '../lib/parts';
import styles from './Uncategorised.module.css';

/** The label of a transaction that still needs a category: a warning icon and the words. */
export function Uncategorised({ text }: { text?: string | null }) {
  return (
    <span className={styles.label}>
      <TriangleAlert aria-hidden />
      <span className={styles.text}>{text ?? UNCATEGORISED_NAME}</span>
    </span>
  );
}
