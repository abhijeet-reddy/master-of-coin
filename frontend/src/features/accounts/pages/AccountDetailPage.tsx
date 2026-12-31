import { useParams } from 'react-router-dom';
import { useSetPageMeta } from '@/app/shell/routeMeta';
import { isInvestmentType } from '@/lib/accountTypes';
import { RecordedAmounts } from '@/lib/RecordedAmounts';
import { AccountLedger } from '@/features/transactions';
import { ErrorState, GridCell, Panel, PanelGrid, Skeleton } from '@/ui';
import { AccountDialogsProvider } from '../components/AccountDialogsProvider';
import {
  DetailError,
  DriftPanel,
  HistoryPanel,
  ProviderPanel,
  SummaryPanel,
  ValueHistoryPanel,
} from '../components/DetailPanels';
import { UnitPanels } from '../components/UnitPanels';
import { VestBanner } from '../components/VestBanner';
import { ZerodhaPanel } from '../components/ZerodhaPanel';
import {
  useAccount,
  useBankProviders,
  useConvertedAccount,
  useInvestmentProviders,
} from '../hooks/useAccountQueries';
import { convertedOf, providerState } from '../lib/accountsModel';
import { isUnitAccount } from '../lib/unitsModel';
import styles from '../components/Accounts.module.css';
import { cx } from '@/ui/cx';

/** `/accounts/:id`: summary, history, then provider and drift or the units held, and the ledger. */
export function AccountDetailPage() {
  return (
    <AccountDialogsProvider>
      <AccountDetailView />
    </AccountDialogsProvider>
  );
}

function AccountDetailView() {
  const { id = '' } = useParams();
  const account = useAccount(id);
  const banks = useBankProviders();
  const investments = useInvestmentProviders();
  const a = account.data;
  const { base, converted } = useConvertedAccount(a);
  useSetPageMeta(a?.name, [{ label: 'Accounts', to: '/accounts' }]);

  if (account.error)
    return <DetailError error={account.error} onRetry={() => void account.refetch()} />;
  if (!a) return <DetailSkeleton />;
  const provider = providerState(a, banks.data ?? [], investments.data ?? []);
  const providersReady = !!banks.data && !!investments.data;
  const retryProviders = () => {
    void banks.refetch();
    void investments.refetch();
  };

  return (
    <div className={styles.page}>
      {isUnitAccount(a) ? <VestBanner accountId={a.id} /> : null}
      <PanelGrid>
        <GridCell span={4} spanMd={12}>
          <SummaryPanel account={a} converted={convertedOf(converted)} base={base} />
        </GridCell>
        <GridCell span={8} spanMd={12}>
          {a.valued_since ? <ValueHistoryPanel account={a} /> : <HistoryPanel account={a} />}
        </GridCell>
        {isUnitAccount(a) ? (
          <UnitPanels account={a} provider={provider} />
        ) : provider.zerodha ? (
          // Connected, but its units could not be read yet.
          <GridCell span={12}>
            <ZerodhaPanel account={a} provider={provider} zerodha={provider.zerodha} />
          </GridCell>
        ) : (
          <>
            <GridCell span={6} spanMd={12}>
              {providersReady ? (
                <ProviderPanel account={a} provider={provider} />
              ) : (
                <ProvidersPending
                  title="Provider"
                  error={banks.error ?? investments.error}
                  retry={retryProviders}
                />
              )}
            </GridCell>
            <GridCell span={6} spanMd={12}>
              {providersReady ? (
                <RecordedAmounts>
                  <DriftPanel account={a} provider={provider} />
                </RecordedAmounts>
              ) : (
                <ProvidersPending
                  title="Drift"
                  error={banks.error ?? investments.error}
                  retry={retryProviders}
                />
              )}
            </GridCell>
          </>
        )}
      </PanelGrid>
      <section aria-label="Transactions" className={cx(styles.ledger, 'moc-sweep')}>
        <AccountLedger account={a} canAdd={!isInvestmentType(a.account_type)} />
      </section>
    </div>
  );
}

function ProvidersPending({
  title,
  error,
  retry,
}: {
  title: string;
  error: unknown;
  retry: () => void;
}) {
  return (
    <Panel title={title}>
      {error ? <ErrorState compact error={error} onRetry={retry} /> : <Skeleton lines={3} />}
    </Panel>
  );
}

function DetailSkeleton() {
  return (
    <div className={styles.page} aria-busy="true">
      <span className="sr-only">Loading</span>
      <PanelGrid>
        <GridCell span={4} spanMd={12}>
          <Panel title="Account">
            <Skeleton height={40} width="60%" />
            <Skeleton lines={2} />
          </Panel>
        </GridCell>
        <GridCell span={8} spanMd={12}>
          <Panel title="Balance history">
            <Skeleton height={220} />
          </Panel>
        </GridCell>
      </PanelGrid>
    </div>
  );
}
