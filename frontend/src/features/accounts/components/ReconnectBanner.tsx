import { CalendarClock, Link2, TriangleAlert, type LucideIcon } from 'lucide-react';
import type { ReactNode } from 'react';
import type { Account } from '@/api/types';
import { DateStyle } from '@/lib/format';
import { usePreferences } from '@/lib/preferences';
import { Button, ButtonVariant, ControlSize } from '@/ui';
import { useConnectBank } from '../hooks/useAccountMutations';
import { useAllAccounts, useBankProviders } from '../hooks/useAccountQueries';
import { accountsDueReconnect, accountsNeedingReauth, consentLapsed } from '../lib/accountsModel';
import styles from './Accounts.module.css';

/** "a", "a and b", "a, b and c". */
const listNames = (names: string[]) =>
  names.length < 2 ? (names[0] ?? '') : `${names.slice(0, -1).join(', ')} and ${names.at(-1)}`;

/**
 * Shown while a bank asks the user to confirm access again, and in the last
 * days before it will. Syncs run in the background, so this is a banner rather
 * than a redirect; Reconnect starts the bank's own reconnect for that account,
 * keeping its history.
 */
export function ReconnectBanner() {
  const { fmt } = usePreferences();
  const accounts = useAllAccounts();
  const banks = useBankProviders();
  const connect = useConnectBank();
  if (!accounts.data || !banks.data) return null;
  const expired = accountsNeedingReauth(banks.data, accounts.data);
  const due = accountsDueReconnect(banks.data, accounts.data);
  const day = (iso: string) => fmt.date(iso, DateStyle.Medium);
  const soonest = due[0];
  return (
    <>
      {expired.length ? (
        <Prompt
          icon={TriangleAlert}
          label="Bank needs you to reconnect"
          title="Your bank needs you to confirm access again"
          accounts={expired}
          connect={connect}
        >
          Syncing is paused for {listNames(expired.map((a) => a.name))} until you reconnect. Your
          imported transactions stay as they are.
        </Prompt>
      ) : null}
      {soonest ? (
        <Prompt
          icon={CalendarClock}
          label="Bank access ends soon"
          title={
            consentLapsed(soonest.expiresAt)
              ? `Bank access ended on ${day(soonest.expiresAt)}`
              : `Reconnect before ${day(soonest.expiresAt)}`
          }
          accounts={due.map((d) => d.account)}
          connect={connect}
        >
          {due.length === 1
            ? `Reconnect ${soonest.account.name} to keep it syncing.`
            : `Bank access runs until ${listNames(due.map((d) => `${day(d.expiresAt)} for ${d.account.name}`))}. Reconnect to keep syncing.`}{' '}
          Your imported transactions stay as they are.
        </Prompt>
      ) : null}
    </>
  );
}

function Prompt({
  icon: Icon,
  label,
  title,
  accounts,
  connect,
  children,
}: {
  icon: LucideIcon;
  label: string;
  title: string;
  accounts: Account[];
  connect: ReturnType<typeof useConnectBank>;
  children: ReactNode;
}) {
  const single = accounts.length === 1;
  return (
    <section className={styles.reauth} aria-label={label}>
      <Icon aria-hidden className={styles.reauthIcon} />
      <div className={styles.reauthBody}>
        <p className={styles.reauthTitle}>{title}</p>
        <p className={styles.reauthText}>{children}</p>
      </div>
      <div className={styles.reauthActions}>
        {accounts.map((a) => (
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
