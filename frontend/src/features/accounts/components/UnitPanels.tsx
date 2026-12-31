import { CalendarClock, MoreHorizontal, Pencil, Plus, Tag, Trash2 } from 'lucide-react';
import { useState } from 'react';
import type { Account, AccountHoldings, Holding, HoldingChange } from '@/api/types';
import { RecordedAmounts } from '@/lib/RecordedAmounts';
import { DateStyle, SignDisplay, toNumber } from '@/lib/format';
import { usePreferences } from '@/lib/preferences';
import {
  Badge,
  Button,
  ButtonVariant,
  ControlSize,
  EmptyState,
  GridCell,
  IconButton,
  Menu,
  MenuItem,
  MenuSeparator,
  Money,
  Panel,
  PanelState,
  Skeleton,
  Tone,
} from '@/ui';
import { useHoldings } from '../hooks/useHoldings';
import { changeTitle, formatPrice, formatUnits, KIND_LABEL, priceLine } from '../lib/unitsModel';
import { isArchived } from '../lib/accountsModel';
import {
  AddHoldingDialog,
  CashDialog,
  ChangeUnitsDialog,
  PriceDialog,
  RemoveHoldingDialog,
  StopUnitsDialog,
} from './HoldingDialogs';
import { UnvestedPanel } from './UnvestedPanel';
import { ScheduleDialog } from './VestDialogs';
import acc from './Accounts.module.css';
import styles from './Units.module.css';

enum UnitDialog {
  Add = 'add',
  Change = 'change',
  Price = 'price',
  Remove = 'remove',
  Cash = 'cash',
  Stop = 'stop',
  Schedule = 'schedule',
}

interface DialogState {
  kind: UnitDialog;
  holding?: Holding;
  open: boolean;
  seq: number;
}

type Show = (kind: UnitDialog, holding?: Holding) => void;

/** Holdings and their dated changes, for an account valued by units. */
export function UnitPanels({ account }: { account: Account }) {
  const query = useHoldings(account.id);
  const [dialog, setDialog] = useState<DialogState | null>(null);
  const show: Show = (kind, holding) =>
    setDialog((d) => ({ kind, holding, open: true, seq: (d?.seq ?? 0) + 1 }));
  const skeleton = (
    <div className={acc.pad}>
      <Skeleton lines={3} />
    </div>
  );
  const archived = isArchived(account);
  return (
    <>
      <GridCell span={7} spanMd={12}>
        <Panel
          title="Holdings"
          flush
          actions={
            archived ? null : (
              <Button
                size={ControlSize.Sm}
                icon={<Plus aria-hidden />}
                disabled={!query.data}
                onClick={() => show(UnitDialog.Add)}
              >
                Add holding
              </Button>
            )
          }
        >
          <PanelState query={query} skeleton={skeleton}>
            {(data) => <HoldingList data={data} show={show} />}
          </PanelState>
        </Panel>
      </GridCell>
      <GridCell span={5} spanMd={12}>
        <UnvestedPanel
          query={query}
          archived={archived}
          onEdit={(holding) => show(UnitDialog.Schedule, holding)}
        />
      </GridCell>
      <GridCell span={12}>
        <Panel title="Unit changes" flush>
          <PanelState query={query} skeleton={skeleton}>
            {(data) => <ChangeList changes={data.changes} currency={String(data.currency)} />}
          </PanelState>
        </Panel>
      </GridCell>
      {dialog && query.data ? (
        <RecordedAmounts>
          <OpenDialog
            key={dialog.seq}
            account={account}
            data={query.data}
            dialog={dialog}
            onOpenChange={(open) => !open && setDialog((d) => d && { ...d, open: false })}
          />
        </RecordedAmounts>
      ) : null}
    </>
  );
}

function OpenDialog({
  account,
  data,
  dialog: { kind, holding, open },
  onOpenChange,
}: {
  account: Account;
  data: AccountHoldings;
  dialog: DialogState;
  onOpenChange: (open: boolean) => void;
}) {
  const common = { open, onOpenChange, account };
  switch (kind) {
    case UnitDialog.Add:
      return <AddHoldingDialog {...common} />;
    case UnitDialog.Cash:
      return <CashDialog {...common} cash={data.cash} />;
    case UnitDialog.Stop:
      return <StopUnitsDialog {...common} holdings={data} />;
    case UnitDialog.Change:
      return holding ? <ChangeUnitsDialog {...common} holding={holding} /> : null;
    case UnitDialog.Price:
      return holding ? <PriceDialog {...common} holding={holding} /> : null;
    case UnitDialog.Schedule:
      return holding ? (
        <ScheduleDialog
          {...common}
          holding={holding}
          vests={data.vests.filter((v) => v.holding_id === holding.id)}
        />
      ) : null;
    case UnitDialog.Remove:
      return holding ? <RemoveHoldingDialog {...common} holding={holding} /> : null;
  }
}

function HoldingList({ data, show }: { data: AccountHoldings; show: Show }) {
  const currency = String(data.currency);
  return (
    <>
      <ul className={styles.holdings}>
        {data.holdings.map((h) => (
          <HoldingRow key={h.id} holding={h} currency={currency} show={show} />
        ))}
        <li>
          <div className={styles.what}>
            <b>Cash</b>
          </div>
          <div className={styles.fig}>
            <Money amount={data.cash} currency={currency} />
          </div>
          <IconButton
            label="Correct cash"
            icon={<Pencil />}
            size={ControlSize.Sm}
            onClick={() => show(UnitDialog.Cash)}
          />
        </li>
      </ul>
      <div className={styles.method}>
        <span>Valued by units x market price</span>
        <Button
          size={ControlSize.Sm}
          variant={ButtonVariant.Ghost}
          onClick={() => show(UnitDialog.Stop)}
        >
          Enter by hand instead
        </Button>
      </div>
    </>
  );
}

function HoldingRow({
  holding: h,
  currency,
  show,
}: {
  holding: Holding;
  currency: string;
  show: Show;
}) {
  const { fmt } = usePreferences();
  const actions = `Actions for ${h.symbol}`;
  return (
    <li>
      <div className={styles.what}>
        <b>{h.name}</b>
        <span className={acc.tags}>
          {h.name === h.symbol ? null : <Badge>{h.symbol}</Badge>}
          <Badge>{KIND_LABEL[h.kind]}</Badge>
          {h.price_old ? <Badge tone={Tone.Warn}>Old price</Badge> : null}
        </span>
      </div>
      <div className={styles.fig}>
        <Money amount={h.value} currency={currency} />
        <small>
          {formatUnits(h.units, fmt)} x {formatPrice(h.price, h.price_currency, fmt)}
        </small>
      </div>
      <div className={styles.source}>
        {priceLine(h, fmt)}
        {h.price_error ? <span className={styles.problem}>{h.price_error}</span> : null}
      </div>
      <Menu
        label={actions}
        trigger={<IconButton label={actions} icon={<MoreHorizontal />} size={ControlSize.Sm} />}
      >
        <MenuItem icon={<Pencil aria-hidden />} onSelect={() => show(UnitDialog.Change, h)}>
          Change units
        </MenuItem>
        <MenuItem icon={<Tag aria-hidden />} onSelect={() => show(UnitDialog.Price, h)}>
          Type a price
        </MenuItem>
        <MenuItem
          icon={<CalendarClock aria-hidden />}
          onSelect={() => show(UnitDialog.Schedule, h)}
        >
          Vesting schedule
        </MenuItem>
        <MenuSeparator />
        <MenuItem icon={<Trash2 aria-hidden />} danger onSelect={() => show(UnitDialog.Remove, h)}>
          Remove
        </MenuItem>
      </Menu>
    </li>
  );
}

/** Shown before "Show all". */
const FIRST_CHANGES = 6;

function ChangeList({ changes, currency }: { changes: HoldingChange[]; currency: string }) {
  const { fmt } = usePreferences();
  const [all, setAll] = useState(false);
  if (!changes.length)
    return (
      <EmptyState compact title="No changes yet" description="Units you buy or sell show here." />
    );
  const shown = all ? changes : changes.slice(0, FIRST_CHANGES);
  return (
    <>
      <ul className={styles.changes}>
        {shown.map((c) => (
          <li key={c.id}>
            <span className={styles.note}>
              <b>{changeTitle(c)}</b>
              {c.note ? <small>{c.note}</small> : null}
              <small>{fmt.date(c.day, DateStyle.Medium)}</small>
            </span>
            <span className={styles.fig}>
              {toNumber(c.units) ? (
                <span className={styles.delta}>
                  {fmt.number(c.units, { maximumFractionDigits: 10, sign: SignDisplay.Always })}
                </span>
              ) : null}
              {toNumber(c.cash_amount) ? (
                <small>
                  {fmt.money(c.cash_amount, currency, { sign: SignDisplay.Always })} cash
                </small>
              ) : null}
            </span>
          </li>
        ))}
      </ul>
      {changes.length > FIRST_CHANGES ? (
        <div className={styles.method}>
          <Button
            size={ControlSize.Sm}
            variant={ButtonVariant.Ghost}
            aria-expanded={all}
            onClick={() => setAll(!all)}
          >
            {all ? 'Show fewer' : `Show all ${changes.length}`}
          </Button>
        </div>
      ) : null}
    </>
  );
}
