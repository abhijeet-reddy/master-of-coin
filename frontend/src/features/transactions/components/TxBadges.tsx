import { ArrowLeftRight, NotebookText, Shapes, Split, UserRound } from 'lucide-react';
import { Badge, Money, SignDisplay, Tone } from '@/ui';
import type { LedgerRow } from '../lib/ledger';

/** Row facts as words, never colour alone: what a filtered list counts, split, paid by, transfer, note, foreign currency. */
export function TxBadges({ row, base }: { row: LedgerRow; base: string }) {
  return (
    <>
      {row.counted !== null ? (
        <Badge icon={<Shapes aria-hidden />}>
          Counts <Money amount={row.counted} currency={row.currency} sign={SignDisplay.Never} />
        </Badge>
      ) : null}
      {row.split ? (
        <Badge icon={<Split aria-hidden />}>
          Split <b>{row.split.count > 1 ? `${row.split.count} people` : row.split.name}</b>{' '}
          <Money amount={row.split.othersTotal} currency={row.currency} sign={SignDisplay.Never} />
        </Badge>
      ) : null}
      {row.paidBy ? (
        <Badge tone={Tone.Warn} icon={<UserRound aria-hidden />}>
          Paid by <span>{row.paidBy}</span>
        </Badge>
      ) : null}
      {row.transfer ? (
        <Badge icon={<ArrowLeftRight aria-hidden />}>
          Transfer {row.transfer.direction} <b>{row.transfer.account}</b>
        </Badge>
      ) : null}
      {row.hasNote ? <Badge icon={<NotebookText aria-hidden />}>Note</Badge> : null}
      {row.currency !== base ? <Badge>{row.currency}</Badge> : null}
    </>
  );
}
