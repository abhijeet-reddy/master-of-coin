import type { ReactNode } from 'react';
import { cx } from './cx';
import styles from './Stat.module.css';

export interface StatProps {
  label: ReactNode;
  /** Usually a <Money>, a count or a percentage. */
  value: ReactNode;
  /** Delta, comparison or a meter. */
  foot?: ReactNode;
}

/** Labelled figure, one cell of a <StatGroup>. */
export function Stat({ label, value, foot }: StatProps) {
  return (
    <div className={styles.stat}>
      <dt className={styles.label}>{label}</dt>
      <dd className={styles.value}>{value}</dd>
      {foot ? <dd className={styles.foot}>{foot}</dd> : null}
    </div>
  );
}

export interface StatGroupProps {
  children: ReactNode;
  label?: string;
  /** Never cut a value: a cell grows to fit its figure, and cells wrap when a row is too narrow. */
  fit?: boolean;
}

/** Hairline grid of stats (a description list). */
export function StatGroup({ children, label, fit }: StatGroupProps) {
  return (
    <dl className={cx(styles.group, fit && styles.fit)} aria-label={label}>
      {children}
    </dl>
  );
}
