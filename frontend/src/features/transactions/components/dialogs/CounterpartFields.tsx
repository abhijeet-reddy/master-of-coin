import { useEffect, useId, useState } from 'react';
import { toApiError } from '@/api/client';
import { DateStyle } from '@/lib/format';
import { usePreferences } from '@/lib/preferences';
import { Badge, Combobox, Field, Input, Money, SignDisplay, Skeleton, Switch, Tone } from '@/ui';
import {
  createsCounterpart,
  emptyCounterpart,
  impliedRate,
  legGapPercent,
  type CounterpartDraft,
} from '../../forms/transferForm';
import { useAccounts, useConvertCandidates, type TransferSide } from '../../hooks/useTxQueries';
import { accountOptions } from '../../lib/options';
import { AlertKind } from '../alertKind';
import { FormAlert } from '../FormAlert';
import styles from './Dialogs.module.css';

interface Props {
  tx: TransferSide;
  ownAccountId: string;
  value: CounterpartDraft;
  onChange: (patch: Partial<CounterpartDraft>) => void;
  /** Transactions other rows of the same import already use, by row number. */
  taken?: ReadonlyMap<string, number>;
  /** Ask for the amount when the currencies differ, instead of offering a blank. */
  amountRequired?: boolean;
}

/** Two amounts are the same when they agree to the cent. */
const EXACT = 0.005;

function useDebounced(value: string, delay: number) {
  const [out, setOut] = useState(value);
  useEffect(() => {
    const t = window.setTimeout(() => setOut(value), delay);
    return () => window.clearTimeout(t);
  }, [value, delay]);
  return out;
}

/**
 * The other side of a transfer: pick the account, then link a transaction that is
 * already there or create a new one. Used by the convert dialog and the import review.
 */
export function CounterpartFields({
  tx,
  ownAccountId,
  value,
  onChange,
  taken,
  amountRequired = false,
}: Props) {
  const { fmt } = usePreferences();
  const accounts = useAccounts();
  const group = useId();
  const [showSearch, setShowSearch] = useState(false);
  const [search, setSearch] = useState('');
  const { accountId, candidateId, createNew, cross, different, counterpartAmount: amount } = value;
  const q = useDebounced(search, 400);
  const txAmount = useDebounced(tx.amount, 400);
  const candidatesQuery = useConvertCandidates({ ...tx, amount: txAmount }, accountId, q);

  const own = accounts.data?.find((a) => a.id === ownAccountId);
  const counterpart = accounts.data?.find((a) => a.id === accountId);
  const ownCur = own ? String(own.currency) : undefined;
  const cpCur = counterpart ? String(counterpart.currency) : undefined;
  const originalAbs = Math.abs(Number(tx.amount));
  const credit = Number(tx.amount) > 0;
  const candidates = candidatesQuery.data?.candidates ?? [];
  const total = candidatesQuery.data?.total ?? 0;
  const searching = q.trim().length > 0;
  const showAmount = cross || different;
  const gap = !cross && different ? legGapPercent(String(originalAbs), amount) : null;
  const rate = cross ? impliedRate(String(originalAbs), amount) : null;

  // The draft has to know there is nothing to choose from, because whoever submits it can't tell.
  const nothingToLink =
    candidatesQuery.isSuccess && candidates.length === 0 && !searching && txAmount === tx.amount;
  const reported = value.nothingToLink;
  useEffect(() => {
    if (nothingToLink !== reported) onChange({ nothingToLink });
  }, [nothingToLink, reported, onChange]);

  const pickAccount = (id: string) => {
    const other = accounts.data?.find((a) => a.id === id);
    onChange({
      ...emptyCounterpart,
      accountId: id,
      cross: !!own && !!other && String(other.currency) !== ownCur,
    });
    setShowSearch(false);
    setSearch('');
  };
  // A pick that is no longer in the list would be linked without being seen.
  const changeSearch = (text: string) => {
    setSearch(text);
    if (candidateId) onChange({ candidateId: null });
  };

  return (
    <>
      <Field label={credit ? 'From account' : 'To account'} required>
        <Combobox
          value={accountId || null}
          onChange={(v) => pickAccount(v ?? '')}
          options={accountOptions(accounts.data, {
            excludeDebt: true,
            excludeIds: [ownAccountId],
          })}
          placeholder="Pick an account"
          searchPlaceholder="Search accounts"
        />
      </Field>

      {counterpart && !createNew ? (
        <div className={styles.section}>
          <div className={styles.sectionHead}>
            <p className={styles.kicker}>[ Link an existing transaction ]</p>
          </div>
          {showSearch ? (
            <Field
              label="Search this account"
              hint="Title or notes. Finds transactions outside the suggested window."
            >
              <Input
                value={search}
                onChange={(e) => changeSearch(e.target.value)}
                placeholder="Search existing transactions"
                autoFocus
              />
            </Field>
          ) : (
            <button type="button" className={styles.linkBtn} onClick={() => setShowSearch(true)}>
              Search this account instead
            </button>
          )}

          {candidatesQuery.isError ? (
            <FormAlert>{toApiError(candidatesQuery.error).message}</FormAlert>
          ) : candidatesQuery.isLoading ? (
            <Skeleton lines={3} />
          ) : candidates.length > 0 ? (
            <>
              <p className={styles.hint}>
                {total > candidates.length
                  ? searching
                    ? `Showing ${candidates.length} of ${total} results. Narrow your search.`
                    : `Showing ${candidates.length} of ${total} matches.`
                  : searching
                    ? 'Matching transactions on this account.'
                    : 'Suggested transactions to link.'}
              </p>
              <div
                className={`${styles.candidates} moc-stagger`}
                role="radiogroup"
                aria-label="Transaction to link"
              >
                {candidates.map((c) => {
                  const abs = Math.abs(Number(c.amount));
                  const diff = Math.abs(abs - originalAbs);
                  const takenBy = c.id === candidateId ? undefined : taken?.get(c.id);
                  return (
                    <label key={c.id} className={styles.candidate}>
                      <input
                        type="radio"
                        name={group}
                        checked={candidateId === c.id}
                        disabled={takenBy !== undefined}
                        onChange={() => onChange({ candidateId: c.id })}
                      />
                      <span>
                        {c.title || 'Untitled'}
                        <span className={styles.candMeta}>
                          {fmt.date(c.date, DateStyle.Medium)}
                          {takenBy ? `, used by row ${takenBy}` : null}
                        </span>
                      </span>
                      <span className={styles.candAmt}>
                        <Money amount={c.amount} currency={cpCur} sign={SignDisplay.Always} />
                        {diff < EXACT ? (
                          <Badge tone={Tone.Pos}>Exact match</Badge>
                        ) : (
                          <Badge tone={Tone.Warn}>
                            {fmt.money(diff, cpCur)} {abs < originalAbs ? 'less' : 'more'}
                          </Badge>
                        )}
                      </span>
                    </label>
                  );
                })}
              </div>
            </>
          ) : (
            <p className={styles.hint}>
              {searching
                ? 'No matching transactions on this account.'
                : 'No existing transactions to link. A new one will be created.'}
            </p>
          )}
          {candidates.length > 0 || searching || candidatesQuery.isError ? (
            <button
              type="button"
              className={styles.linkBtn}
              onClick={() => onChange({ createNew: true, candidateId: null })}
            >
              Create a new transaction instead
            </button>
          ) : null}
        </div>
      ) : null}

      {counterpart && createsCounterpart(value) ? (
        <div className={styles.section}>
          <div className={styles.sectionHead}>
            <p className={styles.kicker}>[ New counterpart transaction ]</p>
            {createNew ? (
              <button
                type="button"
                className={styles.linkBtn}
                onClick={() => onChange({ createNew: false })}
              >
                Link an existing one instead
              </button>
            ) : null}
          </div>
          {cross ? (
            <FormAlert kind={AlertKind.Info}>
              {amountRequired
                ? `The accounts use different currencies. Enter the amount on ${counterpart.name}.`
                : `The accounts use different currencies. Enter the amount on ${counterpart.name}, or leave it blank to use the current rate.`}
            </FormAlert>
          ) : (
            <Switch
              checked={different}
              onCheckedChange={(v) => onChange({ different: v })}
              label="Different amount on the other account"
              description="If it differs from this transaction (e.g. a discount or fee)."
            />
          )}
          {showAmount ? (
            <Field
              label={`Amount on ${counterpart.name}`}
              required={amountRequired}
              hint={rate ? `1 ${ownCur} = ${rate.toFixed(4)} ${cpCur}` : undefined}
            >
              <Input
                numeric
                inputMode="decimal"
                leading={cpCur}
                value={amount}
                onChange={(e) => onChange({ counterpartAmount: e.target.value })}
                placeholder="0.00"
              />
            </Field>
          ) : null}
          {gap ? (
            <FormAlert kind={AlertKind.Warn}>
              The amounts differ by {gap}%. Check that is right before you go on.
            </FormAlert>
          ) : null}
        </div>
      ) : null}
    </>
  );
}
