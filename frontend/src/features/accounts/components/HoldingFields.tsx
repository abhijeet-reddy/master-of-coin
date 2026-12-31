import { Search } from 'lucide-react';
import { useId, useState } from 'react';
import { toApiError } from '@/api/client';
import { HoldingKind, type InstrumentMatch } from '@/api/types';
import { usePreferences } from '@/lib/preferences';
import {
  Badge,
  Button,
  ButtonVariant,
  ChoiceCards,
  ControlSize,
  Field,
  Input,
  Skeleton,
} from '@/ui';
import { needsPrice, type HoldingErrors, type HoldingValues } from '../forms/holdingForm';
import { useInstrumentSearch, usePickInstrument, useValuePreview } from '../hooks/useHoldings';
import { formatPrice, formatUnits, instrumentKey, KIND_LABEL, priceLine } from '../lib/unitsModel';
import { Notice } from './Notice';
import { NoticeKind } from './noticeKind';
import form from './Accounts.module.css';
import styles from './Units.module.css';

export interface HoldingDraft {
  value: HoldingValues;
  errors: HoldingErrors;
  patch: (p: Partial<HoldingValues>) => void;
  /** The account's currency. */
  currency: string;
}

/** What is held, how many units, the price when the market has none, and optionally the cash. */
export function HoldingFields({ draft, cash }: { draft: HoldingDraft; cash?: boolean }) {
  const { value: v, errors, patch } = draft;
  const units = (
    <Field
      label="Units you hold"
      required
      error={errors.units}
      hint="Enter 0 if nothing has vested yet."
    >
      <Input
        numeric
        autoComplete="off"
        value={v.units}
        onChange={(e) => patch({ units: e.target.value })}
      />
    </Field>
  );
  return (
    <>
      <InstrumentPicker draft={draft} />
      {needsPrice(v) ? (
        <>
          <Notice kind={NoticeKind.Warn}>
            {v.quote?.problem} Type a price, and check the symbol is right.
          </Notice>
          <Field label="Price of one unit" required error={errors.price}>
            <Input
              numeric
              autoComplete="off"
              leading={v.quote?.price_currency}
              value={v.price}
              onChange={(e) => patch({ price: e.target.value })}
            />
          </Field>
        </>
      ) : null}
      {cash ? (
        <div className={form.two}>
          {units}
          <Field label="Cash in the account" error={errors.cash}>
            <Input
              numeric
              autoComplete="off"
              leading={draft.currency}
              placeholder="0.00"
              value={v.cash}
              onChange={(e) => patch({ cash: e.target.value })}
            />
          </Field>
        </div>
      ) : (
        units
      )}
    </>
  );
}

/** Units x price + cash = total, worked out by the server while the user types. */
export function ValueLine({ value, currency }: { value: HoldingValues; currency: string }) {
  const { fmt } = usePreferences();
  const preview = useValuePreview(value, currency);
  const total = preview?.query.data?.total;
  return (
    <p className={styles.sum} role="status">
      {preview?.query.error ? (
        toApiError(preview.query.error).message
      ) : preview && total && value.quote ? (
        <>
          {formatUnits(value.units, fmt)} x{' '}
          {formatPrice(preview.price, value.quote.price_currency, fmt)}
          {Number(value.cash) ? ` + ${fmt.money(value.cash, currency)} cash` : ''} ={' '}
          <b>{fmt.money(total, currency)}</b>
        </>
      ) : null}
    </p>
  );
}

function InstrumentPicker({ draft }: { draft: HoldingDraft }) {
  const { value: v, errors, patch } = draft;
  const pick = usePickInstrument(patch);
  const search = useInstrumentSearch();
  const [text, setText] = useState('');
  const hintId = useId();
  const find = () => {
    if (text.trim() && !search.isPending) search.mutate(text.trim());
  };
  if (v.instrument)
    return <Picked draft={draft} instrument={v.instrument} onChange={() => pick(null)} />;

  const found = search.data;
  // What was typed, read as a symbol, is a guess: only for when the search has nothing.
  const options = found?.matches.length ? found.matches : (found?.typed ?? []);
  return (
    <>
      <div className={styles.find}>
        <Field
          label="Stock, fund or coin"
          required
          error={errors.instrument}
          hint={<span id={hintId}>A symbol such as AMZN or BTC, or a name.</span>}
        >
          <Input
            leading={<Search />}
            autoComplete="off"
            autoCapitalize="characters"
            enterKeyHint="search"
            value={text}
            onChange={(e) => setText(e.target.value)}
            onKeyDown={(e) => {
              // Enter searches; it must not submit the form around it.
              if (e.key !== 'Enter') return;
              e.preventDefault();
              find();
            }}
          />
        </Field>
        <Button onClick={find} loading={search.isPending} disabled={!text.trim()}>
          Find
        </Button>
      </div>
      {search.error ? <Notice>{toApiError(search.error).message}</Notice> : null}
      {found?.note ? <Notice kind={NoticeKind.Info}>{found.note}</Notice> : null}
      {options.length ? (
        <div className={styles.results}>
          <ChoiceCards
            label="Which one?"
            value={null}
            options={options.map((o) => ({
              value: instrumentKey(o),
              label: o.name === o.symbol ? o.symbol : `${o.symbol}, ${o.name}`,
              hint: instrumentHint(o),
            }))}
            onChange={(key) => pick(options.find((o) => instrumentKey(o) === key) ?? null)}
          />
        </div>
      ) : found ? (
        <p className={styles.sum} role="status">
          Nothing found for &quot;{search.variables}&quot;. Try the symbol.
        </p>
      ) : null}
    </>
  );
}

const EXCHANGE: Record<string, string> = { US: 'US listing', LSE: 'London', XETRA: 'Xetra' };

const instrumentHint = (i: InstrumentMatch) =>
  [
    KIND_LABEL[i.kind],
    i.kind === HoldingKind.Crypto ? null : (EXCHANGE[i.exchange] ?? i.exchange),
    i.price_currency === 'GBX' ? 'priced in pence' : i.price_currency,
  ]
    .filter(Boolean)
    .join(', ');

function Picked({
  draft: { value: v },
  instrument,
  onChange,
}: {
  draft: HoldingDraft;
  instrument: InstrumentMatch;
  onChange: () => void;
}) {
  const { fmt } = usePreferences();
  const q = v.quote;
  return (
    <div className={styles.picked}>
      <div className={styles.what}>
        <b>{instrument.name}</b>
        <span className={form.tags}>
          {instrument.name === instrument.symbol ? null : <Badge>{instrument.symbol}</Badge>}
          <Badge>{KIND_LABEL[instrument.kind]}</Badge>
        </span>
      </div>
      <Button size={ControlSize.Sm} variant={ButtonVariant.Ghost} onClick={onChange}>
        Change
      </Button>
      <div className={styles.source} role="status">
        {!q ? (
          <>
            <span className="sr-only">Fetching the price</span>
            <Skeleton width="70%" height={12} />
          </>
        ) : q.price && q.day && q.source ? (
          <>
            {formatPrice(q.price, q.price_currency, fmt)}.{' '}
            {priceLine({ price_day: q.day, price_source: q.source }, fmt)}
          </>
        ) : (
          'No market price'
        )}
      </div>
    </div>
  );
}
