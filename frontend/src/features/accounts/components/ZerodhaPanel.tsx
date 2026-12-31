import { LogIn, RefreshCw, Unplug } from 'lucide-react';
import { useState } from 'react';
import type { Account, ZerodhaState } from '@/api/types';
import { DateStyle } from '@/lib/format';
import { usePreferences } from '@/lib/preferences';
import { Button, ButtonVariant, ConfirmDialog, Panel, Stat, StatGroup } from '@/ui';
import { useDisconnect, useUpdateUnits } from '../hooks/useAccountMutations';
import { isArchived, type ProviderState } from '../lib/accountsModel';
import { Notice } from './Notice';
import { NoticeKind } from './noticeKind';
import styles from './Accounts.module.css';

/** When the units were read from Zerodha, and the button that reads them again. */
export function ZerodhaPanel({
  account,
  provider,
  zerodha,
}: {
  account: Account;
  provider: ProviderState;
  zerodha: ZerodhaState;
}) {
  const { fmt } = usePreferences();
  const update = useUpdateUnits(account);
  const disconnect = useDisconnect(account);
  const [confirm, setConfirm] = useState(false);
  const archived = isArchived(account);
  return (
    <Panel title="Provider" actions={<span className={styles.meta}>{provider.name}</span>}>
      <div className={styles.stack}>
        <StatGroup label="Provider">
          <Stat
            label="Units read"
            value={zerodha.units_read_at ? fmt.relative(zerodha.units_read_at) : 'Not yet'}
          />
          <Stat label="Zerodha session" value={zerodha.signed_in ? 'Signed in' : 'Ended'} />
        </StatGroup>
        {zerodha.read_problem ? (
          <Notice kind={NoticeKind.Warn}>{zerodha.read_problem}</Notice>
        ) : null}
        <p className={styles.hint}>
          {archived
            ? 'Archived accounts cannot update their units.'
            : zerodha.signed_in || !zerodha.units_read_at
              ? 'Prices update every day by themselves. After you buy or sell, update the units.'
              : `Units last read on ${fmt.date(zerodha.units_read_at, DateStyle.Medium)}. Sign in to Zerodha to update them after you buy or sell. Prices update by themselves.`}
        </p>
        <div className={styles.actionsRow}>
          {archived ? null : (
            <Button
              variant={ButtonVariant.Primary}
              icon={zerodha.signed_in ? <RefreshCw aria-hidden /> : <LogIn aria-hidden />}
              loading={update.pending}
              onClick={update.start}
            >
              {zerodha.signed_in ? 'Update units' : 'Sign in to update units'}
            </Button>
          )}
          <Button
            variant={ButtonVariant.Ghost}
            icon={<Unplug aria-hidden />}
            onClick={() => setConfirm(true)}
          >
            Disconnect
          </Button>
        </div>
      </div>
      <ConfirmDialog
        open={confirm}
        onOpenChange={setConfirm}
        title={`Disconnect ${provider.name}?`}
        confirmLabel="Disconnect"
        onConfirm={() => disconnect.mutateAsync(provider.id ?? '')}
      >
        <p className={styles.confirmText}>
          {account.name} keeps its units, and you change them by hand from then on. The API key is
          deleted when no account uses it.
        </p>
      </ConfirmDialog>
    </Panel>
  );
}
