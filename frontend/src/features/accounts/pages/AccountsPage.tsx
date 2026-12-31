import { Link2, Plus } from 'lucide-react';
import { PageActions } from '@/app/shell/PageActions';
import { combineQueries } from '@/lib/panelQuery';
import { useUrlState } from '@/lib/urlState';
import {
  Button,
  ButtonVariant,
  EmptyState,
  GridCell,
  Panel,
  PanelGrid,
  PanelState,
  Skeleton,
} from '@/ui';
import { AccountDialogsProvider } from '../components/AccountDialogsProvider';
import { AccountGroupSection, ArchivedGroup, type CardContext } from '../components/AccountGroups';
import { ExposurePanel, TotalPanel } from '../components/OverviewPanels';
import { ReconnectBanner } from '../components/ReconnectBanner';
import { SortBar } from '../components/SortBar';
import { useAccountDialogs } from '../hooks/accountDialogs';
import {
  useAccountsSummary,
  useBankProviders,
  useInvestmentProviders,
} from '../hooks/useAccountQueries';
import { accountsOverview } from '../lib/accountsModel';
import { listSchema } from '../lib/listParams';
import { VestBanner } from '../components/VestBanner';
import styles from '../components/Accounts.module.css';

/** `/accounts`: totals, exposure, one group per type, and a collapsed Archived group. */
export function AccountsPage() {
  return (
    <AccountDialogsProvider>
      <AccountsView />
    </AccountDialogsProvider>
  );
}

function AccountsView() {
  const dialogs = useAccountDialogs();
  const query = combineQueries(useAccountsSummary(), useBankProviders(), useInvestmentProviders());
  const [params, setParams] = useUrlState(listSchema);

  return (
    <div className={styles.page}>
      <PageActions>
        <Button icon={<Link2 aria-hidden />} onClick={() => dialogs.openConnect()}>
          Connect provider
        </Button>
        <Button
          variant={ButtonVariant.Primary}
          icon={<Plus aria-hidden />}
          onClick={() => dialogs.openCreate()}
        >
          Add account
        </Button>
      </PageActions>
      <ReconnectBanner />
      <VestBanner />
      <PanelState
        query={query}
        skeleton={<ListSkeleton />}
        empty={([summary]) =>
          summary.accounts.length === 0 ? (
            <Panel>
              <EmptyState
                title="No accounts yet"
                description="Add the places your money lives: bank accounts, cards, cash, a brokerage."
                action={
                  <Button
                    variant={ButtonVariant.Primary}
                    icon={<Plus aria-hidden />}
                    onClick={() => dialogs.openCreate()}
                  >
                    Add account
                  </Button>
                }
              />
            </Panel>
          ) : null
        }
      >
        {([summary, banks, investments]) => {
          const base = String(summary.currency);
          const o = accountsOverview(summary, params.sort);
          const ctx: CardContext = { base, banks, investments };
          return (
            <>
              <PanelGrid>
                <GridCell span={5} spanMd={12}>
                  <TotalPanel o={o} base={base} />
                </GridCell>
                <GridCell span={7} spanMd={12}>
                  <ExposurePanel o={o} base={base} />
                </GridCell>
              </PanelGrid>
              <SortBar
                sort={params.sort}
                onSort={(sort) => setParams({ sort })}
                convertedTo={o.currencies.length > 1 ? base : null}
              />
              {o.groups.map((g) => (
                <AccountGroupSection key={g.type} group={g} ctx={ctx} />
              ))}
              {o.archived.length ? (
                <ArchivedGroup
                  accounts={o.archived}
                  ctx={ctx}
                  open={params.archived}
                  onToggle={(archived) => setParams({ archived })}
                />
              ) : null}
            </>
          );
        }}
      </PanelState>
    </div>
  );
}

function ListSkeleton() {
  return (
    <div className={styles.skeleton}>
      <PanelGrid>
        <GridCell span={5} spanMd={12}>
          <Panel title="Total balance">
            <Skeleton height={72} width="70%" />
            <Skeleton lines={2} />
          </Panel>
        </GridCell>
        <GridCell span={7} spanMd={12}>
          <Panel title="Exposure by type">
            <Skeleton lines={5} height={14} />
          </Panel>
        </GridCell>
      </PanelGrid>
      <div className={`${styles.grid} moc-stagger`}>
        {[0, 1, 2].map((i) => (
          <div key={i} className={styles.card}>
            <Skeleton width="50%" />
            <Skeleton height={32} width="70%" />
            <Skeleton />
          </div>
        ))}
      </div>
    </div>
  );
}
