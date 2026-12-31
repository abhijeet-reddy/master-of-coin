import { Pencil, Plus } from 'lucide-react';
import type { UseQueryResult } from '@tanstack/react-query';
import type { AccountHoldings, Holding, Vest } from '@/api/types';
import { DateStyle } from '@/lib/format';
import { usePreferences } from '@/lib/preferences';
import {
  Badge,
  Button,
  ButtonVariant,
  ControlSize,
  Menu,
  MenuItem,
  Panel,
  PanelState,
  Skeleton,
  Tone,
} from '@/ui';
import { sumUnits } from '../forms/vestForm';
import { formatUnits } from '../lib/unitsModel';
import acc from './Accounts.module.css';
import units from './Units.module.css';
import styles from './Vests.module.css';

/** Shown before the rest is counted. */
const FIRST_VESTS = 8;

/** Units that arrive later. Never part of the balance, and said so. */
export function UnvestedPanel({
  query,
  archived,
  onEdit,
}: {
  query: UseQueryResult<AccountHoldings>;
  archived: boolean;
  onEdit: (holding: Holding) => void;
}) {
  const holdings = query.data?.holdings ?? [];
  const any = !!query.data?.vests.length;
  return (
    <Panel
      title="Unvested"
      actions={
        archived || !holdings.length ? null : (
          <EditSchedule holdings={holdings} any={any} onEdit={onEdit} />
        )
      }
    >
      <PanelState query={query} skeleton={<Skeleton lines={3} />}>
        {({ vests }) =>
          vests.length ? (
            <VestList vests={vests} several={new Set(vests.map((v) => v.holding_id)).size > 1} />
          ) : (
            <p className={units.sum}>
              Do some units arrive later? Add their dates and we&apos;ll ask how many you received.
            </p>
          )
        }
      </PanelState>
    </Panel>
  );
}

function EditSchedule({
  holdings,
  any,
  onEdit,
}: {
  holdings: Holding[];
  any: boolean;
  onEdit: (holding: Holding) => void;
}) {
  const button = (onClick?: () => void) => (
    <Button
      size={ControlSize.Sm}
      variant={ButtonVariant.Secondary}
      icon={any ? <Pencil aria-hidden /> : <Plus aria-hidden />}
      onClick={onClick}
    >
      {any ? 'Edit schedule' : 'Add schedule'}
    </Button>
  );
  if (holdings.length === 1) return button(() => onEdit(holdings[0]));
  return (
    <Menu label="Which holding?" trigger={button()}>
      {holdings.map((h) => (
        <MenuItem key={h.id} onSelect={() => onEdit(h)}>
          {h.symbol}
        </MenuItem>
      ))}
    </Menu>
  );
}

function VestList({ vests, several }: { vests: Vest[]; several: boolean }) {
  const { fmt } = usePreferences();
  const total = sumUnits(vests.map((v) => v.units));
  const more = vests.length - FIRST_VESTS;
  return (
    <div className={acc.stack}>
      <div className={styles.unvested}>
        <b>
          {formatUnits(total, fmt)} {total === 1 ? 'unit' : 'units'}
        </b>
        <span>Not in your balance or net worth</span>
      </div>
      <ul className={styles.vests}>
        {vests.slice(0, FIRST_VESTS).map((v) => (
          <li key={v.id}>
            <span>
              {fmt.date(v.day, DateStyle.Medium)}
              {several || v.grant_name ? (
                <small>
                  {[several ? v.symbol : null, v.grant_name].filter(Boolean).join(', ')}
                </small>
              ) : null}
            </span>
            {v.due ? (
              <Badge tone={Tone.Warn}>To confirm</Badge>
            ) : v.ask_again_on ? (
              <Badge>Ask {fmt.date(v.ask_again_on, DateStyle.DayMonth)}</Badge>
            ) : (
              <span />
            )}
            <b>{formatUnits(v.units, fmt)}</b>
          </li>
        ))}
      </ul>
      {more > 0 ? (
        <p className={units.sum}>
          And {more} later {more === 1 ? 'date' : 'dates'}. Edit the schedule to see them.
        </p>
      ) : null}
    </div>
  );
}
