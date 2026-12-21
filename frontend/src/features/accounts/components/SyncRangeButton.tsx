import { CalendarRange, ChevronDown, RefreshCw } from 'lucide-react';
import { DEFAULT_SYNC_RANGE, SYNC_RANGE_DAYS, syncRangeLabel } from '@/lib/syncRange';
import { Button, ButtonVariant, ControlSize, IconButton, Menu, MenuItem, MenuLabel } from '@/ui';
import styles from './SyncRangeButton.module.css';

interface Props {
  /** Button text, e.g. "Sync bank" or "Sync now". */
  label: string;
  /** What is being synced, for screen readers. */
  name: string;
  onSync: (days: number) => void;
  loading?: boolean;
  variant?: ButtonVariant;
  size?: ControlSize;
}

/**
 * A bank sync button: one click syncs the default range (last 30 days),
 * the arrow beside it picks how far back to reach.
 */
export function SyncRangeButton({
  label,
  name,
  onSync,
  loading = false,
  variant = ButtonVariant.Secondary,
  size = ControlSize.Md,
}: Props) {
  return (
    <div className={styles.split} role="group" aria-label={`${label}: ${name}`}>
      <Button
        variant={variant}
        size={size}
        icon={<RefreshCw aria-hidden />}
        loading={loading}
        onClick={() => onSync(DEFAULT_SYNC_RANGE)}
        aria-label={`${label}: ${name}`}
        title={`${label}, ${syncRangeLabel(DEFAULT_SYNC_RANGE).toLowerCase()}`}
      >
        {label}
      </Button>
      <Menu
        label="How far back to sync"
        trigger={
          <IconButton
            variant={variant}
            size={size}
            className={styles.more}
            label={`Choose how far back to sync ${name}`}
            icon={<ChevronDown aria-hidden />}
            disabled={loading}
          />
        }
      >
        <MenuLabel>How far back</MenuLabel>
        {SYNC_RANGE_DAYS.map((days) => (
          <MenuItem key={days} icon={<CalendarRange aria-hidden />} onSelect={() => onSync(days)}>
            {syncRangeLabel(days)}
          </MenuItem>
        ))}
      </Menu>
    </div>
  );
}
