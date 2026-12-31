import { ArrowLeftRight, HandCoins, Tag, TriangleAlert } from 'lucide-react';
import type { CSSProperties } from 'react';
import { isSingleGlyph } from '@/lib/emoji';
import { cx } from '@/ui';
import type { LedgerRow } from '../lib/ledger';
import styles from './Transactions.module.css';

/**
 * Category tile: the category's emoji (or a tag glyph) with its colour as the left rule. A
 * transaction that still needs a category gets a warning icon instead.
 */
export function TxTile({ row, large }: { row: LedgerRow; large?: boolean }) {
  const icon = row.category?.icon?.trim();
  // A payment's category is kept, not shown.
  const color = row.payment ? undefined : row.category?.color;
  const style = color ? ({ '--c': color } as CSSProperties) : undefined;
  return (
    <span
      className={cx(styles.tile, large && styles.tileLg, row.uncategorised && styles.tileWarn)}
      style={style}
      aria-hidden
    >
      {row.transfer ? (
        <ArrowLeftRight />
      ) : row.payment ? (
        <HandCoins />
      ) : row.uncategorised ? (
        <TriangleAlert />
      ) : isSingleGlyph(icon) ? (
        icon
      ) : (
        <Tag />
      )}
    </span>
  );
}
