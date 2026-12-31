import { ArrowLeftRight, HandCoins, NotebookText, Shapes, Split, UserRound } from 'lucide-react';
import { Badge, Money, SignDisplay, Tone } from '@/ui';
import type { LedgerRow, PaymentView } from '../lib/ledger';
import { listNames } from '../lib/linkChoices';

/** Row facts as words, never colour alone: what a filtered list counts, split, payment, paid by, transfer, note, foreign currency. */
export function TxBadges({ row, base }: { row: LedgerRow; base: string }) {
  return (
    <>
      {row.counted !== null ? (
        <Badge icon={<Shapes aria-hidden />}>
          Counts <Money amount={row.counted} currency={row.currency} sign={SignDisplay.Never} />
        </Badge>
      ) : null}
      {row.payment ? <PaymentBadges payment={row.payment} /> : null}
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

/** Who the money came from or went to, and whose balances it settled when that isn't theirs. */
export function PaymentBadges({ payment }: { payment: PaymentView }) {
  const { into, person, settles } = payment;
  return (
    <>
      <Badge icon={<HandCoins aria-hidden />}>
        Payment{' '}
        {person ? (
          <>
            {into ? 'from' : 'to'} <b>{person}</b>
          </>
        ) : null}
      </Badge>
      {settles?.length ? (
        <Badge>
          Settles <b>{listNames(settles)}</b>
        </Badge>
      ) : null}
    </>
  );
}
