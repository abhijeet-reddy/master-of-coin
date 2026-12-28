import type { CSSProperties } from 'react';
import { Layers, Tag } from 'lucide-react';
import type { BudgetHealth, Category } from '@/api/types';
import { isSingleGlyph } from '@/lib/emoji';
import { Badge } from '@/ui';
import { cx } from '@/ui/cx';
import { HEALTH } from '../lib/health';
import styles from './Budgets.module.css';

/** OK, Warning or Exceeded, with its icon; "No range" when nothing is active. */
export function HealthBadge({ health, id }: { health: BudgetHealth | null; id?: string }) {
  if (!health) return <Badge>No range</Badge>;
  const { label, tone, Icon } = HEALTH[health];
  return (
    <span id={id}>
      <Badge tone={tone} icon={<Icon aria-hidden />}>
        {label}
      </Badge>
    </span>
  );
}

/** Icons shown before the names; the names say the rest. */
const MAX_ICONS = 3;

function CategoryIcon({ category }: { category: Category | undefined }) {
  const icon = category?.icon?.trim();
  return (
    <span
      className={styles.catIcon}
      style={category?.color ? ({ '--c': category.color } as CSSProperties) : undefined}
      aria-hidden
    >
      {isSingleGlyph(icon) ? icon : <Tag size={12} />}
    </span>
  );
}

/**
 * The budget's categories with their icons and colours; overall budgets read
 * "All spending". Names stay on one line unless `wrap` is set.
 */
export function CategoryTag({
  ids,
  categories,
  wrap = false,
}: {
  ids: string[];
  categories: Map<string, Category>;
  wrap?: boolean;
}) {
  if (!ids.length)
    return (
      <span className={styles.cat}>
        <span className={styles.catIcon} aria-hidden>
          <Layers size={12} />
        </span>
        <span className={styles.catName}>All spending</span>
      </span>
    );
  const names = new Set(ids.map((id) => categories.get(id)?.name ?? 'Unknown category'));
  return (
    <span className={cx(styles.cat, wrap && styles.catWrap)}>
      <span className={styles.catIcons}>
        {ids.slice(0, MAX_ICONS).map((id) => (
          <CategoryIcon key={id} category={categories.get(id)} />
        ))}
      </span>
      <span className={styles.catName}>{[...names].join(', ')}</span>
    </span>
  );
}
