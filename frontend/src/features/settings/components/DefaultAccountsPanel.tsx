import { useState } from 'react';
import { Link } from 'react-router-dom';
import { AccountType, type Account } from '@/api/types';
import { usePreferences } from '@/lib/preferences';
import {
  Button,
  ButtonVariant,
  Combobox,
  EmptyState,
  Field,
  Panel,
  PanelState,
  Skeleton,
  buttonClass,
} from '@/ui';
import { useSaveDefaultAccounts } from '../hooks/useAccountForms';
import { useAccountList } from '../hooks/useSettingsQueries';
import { byCurrency } from '../lib/defaultAccounts';
import { Notice } from './Notice';
import styles from './Settings.module.css';

const spending = (accounts: readonly Account[]) =>
  accounts.filter((a) => a.account_type !== AccountType.DEBT);

/** One account per currency for pulled expenses; the default currency's also starts new transactions. */
export function DefaultAccountsPanel() {
  const query = useAccountList();
  return (
    <Panel title="Default accounts">
      <PanelState
        query={query}
        skeleton={<Skeleton lines={3} height={16} />}
        empty={(accounts) =>
          spending(accounts).length ? null : (
            <EmptyState
              compact
              title="No accounts yet"
              description="Add an account to choose where expenses go."
              action={
                <Link to="/accounts" className={buttonClass()}>
                  Go to accounts
                </Link>
              }
            />
          )
        }
      >
        {(accounts) => <DefaultAccountsForm accounts={spending(accounts)} />}
      </PanelState>
    </Panel>
  );
}

function DefaultAccountsForm({ accounts }: { accounts: Account[] }) {
  const { prefs } = usePreferences();
  // Only what was touched since the last save; everything else follows the server.
  const [picks, setPicks] = useState<Record<string, string | null>>({});
  const save = useSaveDefaultAccounts();
  const rows = byCurrency(accounts, prefs.default_currency).map((g) => {
    const saved = g.accounts.find((a) => a.id === prefs.default_accounts[g.currency])?.id ?? null;
    const pick = picks[g.currency];
    return { ...g, saved, value: pick === undefined ? saved : pick };
  });
  const dirty = rows.some((r) => r.value !== r.saved);

  const submit = () =>
    save.submit(
      Object.fromEntries(rows.flatMap((r) => (r.value ? [[r.currency, r.value]] : []))),
      () => setPicks({})
    );

  return (
    <form
      className={styles.form}
      noValidate
      onSubmit={(e) => {
        e.preventDefault();
        void submit();
      }}
    >
      <p className={styles.lead}>
        An expense you paid is pulled into the account picked for its currency, or into your newest
        account in that currency if none is picked. New transactions start on the account picked for{' '}
        {prefs.default_currency}.
      </p>
      <div className={styles.two}>
        {rows.map((r) => (
          <Field key={r.currency} label={`${r.currency} account`} plain>
            <Combobox
              value={r.value}
              onChange={(v) => setPicks((p) => ({ ...p, [r.currency]: v }))}
              options={r.accounts.map((a) => ({ value: a.id, label: a.name }))}
              placeholder="None"
              searchPlaceholder="Search accounts"
              clearable
              disabled={save.saving}
            />
          </Field>
        ))}
      </div>
      {save.error ? <Notice>{save.error}</Notice> : null}
      <div className={styles.actions}>
        <Button
          type="submit"
          variant={ButtonVariant.Primary}
          loading={save.saving}
          disabled={!dirty}
        >
          Save default accounts
        </Button>
      </div>
    </form>
  );
}
