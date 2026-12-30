import { Eye, EyeOff, TriangleAlert } from 'lucide-react';
import { useRef, useState, type ReactNode } from 'react';
import type { DriftedItem, DriftReport, MissingOnExternal, MissingOnLocal } from '@/api/types';
import { usePreferences } from '@/lib/preferences';
import {
  Badge,
  Button,
  Checkbox,
  ControlSize,
  cx,
  Money,
  Panel,
  SignDisplay,
  Stat,
  StatGroup,
  TabPanel,
  Tabs,
} from '@/ui';
import { useSetDriftIgnored } from '../hooks/useJobQueries';
import {
  changedSplitDiffs,
  compareTotals,
  DRIFT_GROUP_LABEL,
  driftEntries,
  DriftGroup,
  providerName,
  splitsText,
  type DriftEntry,
} from '../lib/driftModel';
import styles from './Jobs.module.css';

const IGNORED = 'ignored';
type DriftTab = DriftGroup | typeof IGNORED;

const GROUPS = [DriftGroup.Drifted, DriftGroup.MissingExternal, DriftGroup.MissingLocal];

const NOTHING_HERE: Record<DriftGroup, string> = {
  [DriftGroup.Drifted]: 'Nothing drifted. Both sides agree.',
  [DriftGroup.MissingExternal]: 'Every split transaction is on the provider.',
  [DriftGroup.MissingLocal]: 'Every provider expense is here.',
};

/** Drift detection result: counts, then each group of items in a tab, then what is ignored. */
export function DriftReportPanel({ jobId, report }: { jobId: string; report: DriftReport }) {
  const s = report.summary;
  const entries = driftEntries(report);
  const open = (group: DriftGroup) => entries.filter((e) => e.group === group && !e.ignored);
  const ignored = entries.filter((e) => e.ignored);
  const [tab, setTab] = useState<DriftTab>(
    () =>
      GROUPS.find((g) => open(g).length > 0) ?? (ignored.length > 0 ? IGNORED : DriftGroup.Drifted)
  );
  // Kept here, so a selection survives a look at another tab.
  const [picked, setPicked] = useState<ReadonlySet<string>>(new Set());
  const lists = { jobId, picked, setPicked };
  return (
    <Panel title="Drift report" flush>
      <StatGroup label="Drift summary" fit>
        <Stat label="Local" value={s.total_local} foot="with splits" />
        <Stat label="Provider" value={s.total_external} foot="expenses" />
        <Stat label="In sync" value={s.synced} />
        <Stat label="Drifted" value={s.drifted} />
        <Stat label="Missing on provider" value={s.missing_on_external} />
        <Stat label="Missing locally" value={s.missing_on_local} />
        {s.ignored ? <Stat label="Ignored" value={s.ignored} /> : null}
      </StatGroup>
      <div className={styles.tabBody}>
        <Tabs<DriftTab>
          value={tab}
          onValueChange={setTab}
          label="Drift groups"
          items={[
            ...GROUPS.map((g) => ({
              value: g,
              label: DRIFT_GROUP_LABEL[g],
              count: open(g).length,
            })),
            { value: IGNORED, label: 'Ignored', count: ignored.length },
          ]}
        >
          {GROUPS.map((g) => (
            <TabPanel key={g} value={g}>
              <ItemList
                {...lists}
                label={DRIFT_GROUP_LABEL[g]}
                entries={open(g)}
                empty={
                  ignored.some((e) => e.group === g)
                    ? 'Nothing left here. The rest is under Ignored.'
                    : NOTHING_HERE[g]
                }
              />
            </TabPanel>
          ))}
          <TabPanel value={IGNORED}>
            <ItemList
              {...lists}
              label="Ignored"
              entries={ignored}
              ignored
              empty="Nothing ignored. Ignore an item to leave it out of every drift check."
            />
          </TabPanel>
        </Tabs>
      </div>
    </Panel>
  );
}

/** One tab: pick items, then ignore them, or stop ignoring them. */
function ItemList({
  jobId,
  label,
  entries,
  empty,
  ignored = false,
  picked,
  setPicked,
}: {
  jobId: string;
  label: string;
  entries: DriftEntry[];
  empty: string;
  /** This is the list of ignored items. */
  ignored?: boolean;
  picked: ReadonlySet<string>;
  setPicked: (next: ReadonlySet<string>) => void;
}) {
  const box = useRef<HTMLDivElement>(null);
  const change = useSetDriftIgnored(jobId);
  const chosen = entries.filter((e) => picked.has(e.id));
  const pick = (ids: string[], on: boolean) => {
    const next = new Set(picked);
    for (const id of ids) {
      if (on) next.add(id);
      else next.delete(id);
    }
    setPicked(next);
  };
  const submit = () =>
    change.mutate(
      { entries: chosen, ignored: !ignored },
      {
        onSuccess: () => {
          pick(
            chosen.map((e) => e.id),
            false
          );
          // The rows and the button just used are gone or disabled.
          box.current?.focus();
        },
      }
    );
  const verb = ignored ? 'Stop ignoring' : 'Ignore';
  return (
    <div ref={box} tabIndex={-1} role="group" aria-label={label} className={styles.group}>
      {entries.length === 0 ? (
        <p className={styles.empty}>{empty}</p>
      ) : (
        <>
          <div className={styles.bar}>
            <Checkbox
              checked={
                chosen.length === 0
                  ? false
                  : chosen.length === entries.length
                    ? true
                    : 'indeterminate'
              }
              onCheckedChange={(on) =>
                pick(
                  entries.map((e) => e.id),
                  on
                )
              }
              label={`Select all (${chosen.length}/${entries.length})`}
              disabled={change.isPending}
            />
            <Button
              size={ControlSize.Sm}
              icon={ignored ? <Eye aria-hidden /> : <EyeOff aria-hidden />}
              disabled={chosen.length === 0}
              loading={change.isPending}
              onClick={submit}
            >
              {chosen.length ? `${verb} ${chosen.length}` : `${verb} selected`}
            </Button>
          </div>
          {ignored ? (
            <p className={styles.barNote}>
              Left out of every drift check until an amount or a share changes.
            </p>
          ) : null}
          <ul className={`${styles.items} moc-stagger`} aria-label={label}>
            {entries.map((e) => {
              const on = picked.has(e.id);
              return (
                <li
                  key={e.id}
                  className={cx(styles.item, styles.pickable)}
                  data-on={on}
                  data-busy={on && change.isPending}
                >
                  <Checkbox
                    checked={on}
                    aria-label={`Select ${e.title}`}
                    onCheckedChange={(v) => pick([e.id], v)}
                    disabled={change.isPending}
                  />
                  <EntryRow
                    entry={e}
                    tag={ignored ? <Badge>{DRIFT_GROUP_LABEL[e.group]}</Badge> : null}
                  />
                </li>
              );
            })}
          </ul>
        </>
      )}
    </div>
  );
}

function EntryRow({ entry, tag }: { entry: DriftEntry; tag: ReactNode }) {
  switch (entry.group) {
    case DriftGroup.Drifted:
      return <DriftedRow item={entry.item} tag={tag} />;
    case DriftGroup.MissingExternal:
      return <MissingExternalRow item={entry.item} tag={tag} />;
    case DriftGroup.MissingLocal:
      return <MissingLocalRow item={entry.item} tag={tag} />;
  }
}

/** "12.00 here, 15.00 on Splitwise" plus what each person paid and owes, where it differs. */
export function DriftDetails({ item }: { item: DriftedItem }) {
  const totals = compareTotals(item);
  const diffs = changedSplitDiffs(item);
  const where = providerName(item.provider_type);
  return (
    <ul className={styles.diffs}>
      <li className={cx(totals.isDifferent && styles.changed)}>
        Total <b>{totals.localTotal}</b> here, <b>{totals.externalTotal}</b> on {where}
        {item.external_description !== item.transaction_title
          ? `, titled "${item.external_description}"`
          : ''}
      </li>
      {diffs.map((d) => (
        <li key={d.name} className={styles.changed}>
          {d.name}: <b>{d.local ?? 'none'}</b> here, <b>{d.external ?? 'none'}</b> on {where}
        </li>
      ))}
    </ul>
  );
}

function DriftedRow({ item, tag }: { item: DriftedItem; tag: ReactNode }) {
  const { fmt } = usePreferences();
  return (
    <>
      <div className={styles.main}>
        <p className={styles.itemTitle}>{item.transaction_title}</p>
        <span className={styles.meta}>
          <span>{fmt.date(item.transaction_date)}</span>
          <span>#{item.external_expense_id}</span>
        </span>
      </div>
      <span className={styles.itemEnd}>
        {tag}
        {item.provider_type ? <Badge>{providerName(item.provider_type)}</Badge> : null}
      </span>
      <DriftDetails item={item} />
    </>
  );
}

function MissingExternalRow({ item, tag }: { item: MissingOnExternal; tag: ReactNode }) {
  const { fmt } = usePreferences();
  return (
    <>
      <div className={styles.main}>
        <p className={styles.itemTitle}>{item.transaction_title}</p>
        <span className={styles.meta}>
          <span>{fmt.date(item.transaction_date)}</span>
          {item.splits.length ? <span>{splitsText(item.splits)}</span> : null}
        </span>
      </div>
      <span className={styles.itemEnd}>
        {tag}
        {item.provider_type ? <Badge>{providerName(item.provider_type)}</Badge> : null}
        <span className={styles.dur}>{Math.abs(parseFloat(item.amount) || 0).toFixed(2)}</span>
      </span>
    </>
  );
}

function MissingLocalRow({ item, tag }: { item: MissingOnLocal; tag: ReactNode }) {
  const { fmt } = usePreferences();
  const unmapped = item.unmapped_users ?? [];
  return (
    <>
      <div className={styles.main}>
        <p className={styles.itemTitle}>{item.description}</p>
        <span className={styles.meta}>
          <span>{fmt.date(item.date)}</span>
          {item.provider_type ? <span>{providerName(item.provider_type)}</span> : null}
          {item.users.length ? (
            <span>
              With {item.users.map((u) => `${u.first_name} ${u.last_name}`.trim()).join(', ')}
            </span>
          ) : null}
        </span>
      </div>
      <span className={styles.itemEnd}>
        {tag}
        <Money amount={item.cost} currency={item.currency_code} sign={SignDisplay.Never} />
      </span>
      {unmapped.length ? (
        <p className={cx(styles.warnNote, styles.diffs)}>
          <TriangleAlert aria-hidden />
          <span>
            Not linked to a person here:{' '}
            {unmapped.map((u) => `${u.first_name} ${u.last_name}`.trim()).join(', ')}. Link them on
            People before pulling, or their share is left out.
          </span>
        </p>
      ) : null}
    </>
  );
}
