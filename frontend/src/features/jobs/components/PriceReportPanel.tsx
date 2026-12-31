import { PriceRefreshStatus, type PriceRefreshReport } from '@/api/types';
import { Badge, Panel, Stat, StatGroup, Table, Td, Th, Tone, Tr } from '@/ui';
import styles from './Jobs.module.css';

const STATUS: Record<PriceRefreshStatus, { label: string; tone: Tone }> = {
  [PriceRefreshStatus.Updated]: { label: 'Updated', tone: Tone.Pos },
  [PriceRefreshStatus.UpToDate]: { label: 'Up to date', tone: Tone.Neutral },
  [PriceRefreshStatus.Failed]: { label: 'Failed', tone: Tone.Crit },
  [PriceRefreshStatus.ByHand]: { label: 'Typed by hand', tone: Tone.Neutral },
};

/** Price refresh result: one row per symbol. A failed one keeps its last price. */
export function PriceReportPanel({ report }: { report: PriceRefreshReport }) {
  const s = report.summary;
  return (
    <Panel title="Price result" flush>
      <StatGroup label="Price summary">
        <Stat label="Updated" value={s.updated} />
        <Stat label="Up to date" value={s.up_to_date} />
        <Stat label="Failed" value={s.failed} />
      </StatGroup>
      {report.symbols.length === 0 ? (
        <p className={styles.empty}>No holdings to price.</p>
      ) : (
        <Table caption="Prices fetched" hideCaption>
          <thead>
            <tr>
              <Th>Holding</Th>
              <Th>Status</Th>
            </tr>
          </thead>
          <tbody>
            {report.symbols.map((x) => (
              <Tr key={`${x.symbol}.${x.exchange}`}>
                <Td>
                  {x.name === x.symbol ? x.symbol : `${x.name} (${x.symbol})`}
                  {x.error ? <div className={styles.summaryErr}>{x.error}</div> : null}
                </Td>
                <Td>
                  <Badge tone={STATUS[x.status].tone}>{STATUS[x.status].label}</Badge>
                </Td>
              </Tr>
            ))}
          </tbody>
        </Table>
      )}
      {report.stale_rates.length ? (
        <p className={styles.empty}>
          No new exchange rate for {report.stale_rates.join(', ')}, so the last one is used.
        </p>
      ) : null}
    </Panel>
  );
}
