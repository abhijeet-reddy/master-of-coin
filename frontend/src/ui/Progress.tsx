import { cx } from './cx';
import styles from './Progress.module.css';

export interface ProgressProps {
  /** Accessible name, e.g. "Import progress". */
  label: string;
  value?: number;
  /** Leave out, or 0, while the amount of work is not known: the bar then only shows activity. */
  max?: number;
}

/** How far a running task is (role=progressbar). For usage against a limit, see Meter. */
export function Progress({ label, value = 0, max = 0 }: ProgressProps) {
  const known = max > 0;
  const done = known ? Math.max(0, Math.min(1, value / max)) : 0;
  return (
    <div
      className={cx(styles.track, !known && styles.unknown)}
      role="progressbar"
      aria-label={label}
      {...(known
        ? {
            'aria-valuemin': 0,
            'aria-valuemax': max,
            'aria-valuenow': value,
            'aria-valuetext': `${value} of ${max}`,
          }
        : {})}
    >
      <div className={styles.fill} style={known ? { transform: `scaleX(${done})` } : undefined} />
    </div>
  );
}
