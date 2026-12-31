import { CalendarClock } from 'lucide-react';
import { useState } from 'react';
import type { DueVest } from '@/api/types';
import { RecordedAmounts } from '@/lib/RecordedAmounts';
import { DateStyle, toNumber } from '@/lib/format';
import { usePreferences } from '@/lib/preferences';
import { Button, ButtonVariant, ControlSize } from '@/ui';
import { useDueVests } from '../hooks/useVests';
import { formatUnits } from '../lib/unitsModel';
import { VestDialog } from './VestDialogs';
import acc from './Accounts.module.css';
import styles from './Vests.module.css';

/**
 * One line per vest whose day has come. It stays until the vest is answered, on the accounts
 * page and on the account's own.
 */
export function VestBanner({ accountId }: { accountId?: string }) {
  const { fmt } = usePreferences();
  const query = useDueVests();
  const [dialog, setDialog] = useState<{ vest: DueVest; open: boolean; seq: number } | null>(null);
  const due = (query.data ?? []).filter((v) => !accountId || v.account_id === accountId);
  return (
    <>
      {due.length ? (
        <section className={styles.banner} aria-label="Vests to confirm">
          <CalendarClock aria-hidden className={acc.reauthIcon} />
          <div className={styles.bannerBody}>
            <p className={acc.reauthTitle}>How many units did you receive?</p>
            <ul>
              {due.map((v) => {
                const day = fmt.date(v.day, DateStyle.Medium);
                const one = toNumber(v.units) === 1;
                return (
                  <li key={v.id}>
                    <span>
                      <b>
                        {formatUnits(v.units, fmt)} {one ? 'unit' : 'units'}
                      </b>{' '}
                      of {v.symbol} {one ? 'was' : 'were'} due to vest on <b>{day}</b>
                      {accountId ? '.' : ` in ${v.account_name}.`}
                    </span>
                    <Button
                      size={ControlSize.Sm}
                      variant={ButtonVariant.Primary}
                      aria-label={`Confirm units of ${v.symbol} for ${day}`}
                      onClick={() =>
                        setDialog((d) => ({ vest: v, open: true, seq: (d?.seq ?? 0) + 1 }))
                      }
                    >
                      Confirm units
                    </Button>
                  </li>
                );
              })}
            </ul>
          </div>
        </section>
      ) : null}
      {dialog ? (
        <RecordedAmounts>
          <VestDialog
            key={dialog.seq}
            vest={dialog.vest}
            open={dialog.open}
            onOpenChange={(open) => !open && setDialog((d) => d && { ...d, open: false })}
          />
        </RecordedAmounts>
      ) : null}
    </>
  );
}
