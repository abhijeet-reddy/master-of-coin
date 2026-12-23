import { Link2, TriangleAlert } from 'lucide-react';
import { Button, ButtonVariant, ControlSize } from '@/ui';
import { useConnectBank } from '../hooks/useAccountMutations';
import { useAllAccounts, useBankProviders } from '../hooks/useAccountQueries';
import { accountsNeedingReauth } from '../lib/accountsModel';
import styles from './Accounts.module.css';

/** "a", "a and b", "a, b and c". */
const listNames = (names: string[]) =>
  names.length < 2 ? (names[0] ?? '') : `${names.slice(0, -1).join(', ')} and ${names.at(-1)}`;

/**
 * Shown while a bank asks the user to confirm access again. Syncs run in the
 * background, so this is a banner rather than a redirect; Reconnect starts the
 * bank's own reconnect for that account, keeping its history.
 */
export function ReconnectBanner() {
  const accounts = useAllAccounts();
  const banks = useBankProviders();
  const connect = useConnectBank();
  if (!accounts.data || !banks.data) return null;
  const expired = accountsNeedingReauth(banks.data, accounts.data);
  if (!expired.length) return null;
  const single = expired.length === 1;
  return (
    <section className={styles.reauth} aria-label="Bank needs you to reconnect">
      <TriangleAlert aria-hidden className={styles.reauthIcon} />
      <div className={styles.reauthBody}>
        <p className={styles.reauthTitle}>Your bank needs you to confirm access again</p>
        <p className={styles.reauthText}>
          Syncing is paused for {listNames(expired.map((a) => a.name))} until you reconnect. Your
          imported transactions stay as they are.
        </p>
      </div>
      <div className={styles.reauthActions}>
        {expired.map((a) => (
          <Button
            key={a.id}
            size={ControlSize.Sm}
            variant={ButtonVariant.Primary}
            icon={<Link2 aria-hidden />}
            loading={connect.isPending && connect.variables === a.id}
            disabled={connect.isPending && connect.variables !== a.id}
            onClick={() => connect.mutate(a.id)}
            aria-label={`Reconnect ${a.name}`}
          >
            {single ? 'Reconnect' : `Reconnect ${a.name}`}
          </Button>
        ))}
      </div>
    </section>
  );
}
