import { CircleHelp, Link2, Minus, Plus } from 'lucide-react';
import { useState } from 'react';
import type { BankMatchCandidate, ParsedTransaction } from '@/api/types';
import { DateStyle } from '@/lib/format';
import { usePreferences } from '@/lib/preferences';
import { Badge, Money, SignDisplay, Tone } from '@/ui';
import type { ImportApi } from '../../hooks/useImport';
import { linkedRows, MatchAction, type RowChoice } from '../../lib/importModel';
import styles from './Dialogs.module.css';

/** Candidates listed before "Show more": the closest ones come first. */
const SHOWN = 3;

const CHOICE_ICON = {
  [MatchAction.Link]: Link2,
  [MatchAction.New]: Plus,
  [MatchAction.Skip]: Minus,
};

/** Sits where the tick box would be: a matched row is decided below, not ticked. */
export function MatchIcon({ choice }: { choice?: RowChoice }) {
  const Icon = choice ? CHOICE_ICON[choice.action] : CircleHelp;
  return (
    <span
      key={choice?.action ?? 'open'}
      className={styles.matchIcon}
      data-open={!choice || undefined}
    >
      <Icon aria-hidden />
    </span>
  );
}

/** Asks what to do with a bank row that looks like a transaction the user already has. */
export function MatchPicker({
  imp,
  row,
  n,
  currency,
}: {
  imp: ImportApi;
  row: ParsedTransaction;
  n: number;
  currency: string;
}) {
  const [more, setMore] = useState(false);
  const matches = row.matches ?? [];
  const choice = imp.state.choices[row.temp_id];
  const choose = (c: RowChoice) => imp.choose(row.temp_id, c);
  const linked = linkedRows(imp.state.rows, imp.state.choices);
  const chosenId = choice?.action === MatchAction.Link ? choice.transactionId : null;
  // The chosen one stays in view when the list is folded again.
  const shown = matches.filter((m, i) => more || i < SHOWN || m.transaction_id === chosenId);
  const group = `match-${row.temp_id}`;

  return (
    <div className={styles.match}>
      <p className={styles.kicker} aria-hidden>
        {matches.length === 1 ? 'You may already have this' : 'You may already have one of these'}
      </p>
      <div
        className={styles.candidates}
        role="radiogroup"
        aria-label={`Row ${n} may already be in your ledger`}
      >
        {shown.map((m) => {
          const takenBy = m.transaction_id === chosenId ? undefined : linked.get(m.transaction_id);
          return (
            <label key={m.transaction_id} className={styles.candidate}>
              <input
                type="radio"
                name={group}
                checked={m.transaction_id === chosenId}
                disabled={takenBy !== undefined}
                onChange={() =>
                  choose({ action: MatchAction.Link, transactionId: m.transaction_id })
                }
              />
              <span className={styles.candTitle}>
                Link to {m.title || 'Untitled'}
                <CandidateMeta match={m} takenBy={takenBy} />
              </span>
              <span className={styles.candAmt}>
                <Money amount={m.amount} currency={currency} sign={SignDisplay.Always} />
                {m.days_apart === 0 ? (
                  <Badge tone={Tone.Pos}>Same day</Badge>
                ) : (
                  <Badge tone={Tone.Warn}>Weaker match</Badge>
                )}
              </span>
            </label>
          );
        })}
        <div className={styles.otherChoices}>
          <label className={styles.candidate}>
            <input
              type="radio"
              name={group}
              checked={choice?.action === MatchAction.New}
              onChange={() => choose({ action: MatchAction.New })}
            />
            <span>
              Import as new
              <span className={styles.candMeta}>It is a separate payment</span>
            </span>
          </label>
          <label className={styles.candidate}>
            <input
              type="radio"
              name={group}
              checked={choice?.action === MatchAction.Skip}
              onChange={() => choose({ action: MatchAction.Skip })}
            />
            <span>
              Skip
              <span className={styles.candMeta}>Asked again next time</span>
            </span>
          </label>
        </div>
      </div>
      {matches.length > SHOWN ? (
        <button
          type="button"
          className={styles.linkBtn}
          aria-expanded={more}
          onClick={() => setMore(!more)}
        >
          {more ? 'Show fewer' : `Show ${matches.length - SHOWN} more`}
        </button>
      ) : null}
    </div>
  );
}

function CandidateMeta({ match: m, takenBy }: { match: BankMatchCandidate; takenBy?: number }) {
  const { fmt } = usePreferences();
  const apart = `${m.days_apart} ${m.days_apart === 1 ? 'day' : 'days'} apart`;
  const parts = [
    fmt.date(m.date, DateStyle.Medium),
    m.days_apart > 0 ? apart : null,
    m.transfer_info
      ? `Transfer ${Number(m.amount) < 0 ? 'to' : 'from'} ${m.transfer_info.linked_account_name}`
      : null,
    takenBy ? `Linked to row ${takenBy}` : null,
  ];
  return <span className={styles.candMeta}>{parts.filter(Boolean).join(', ')}</span>;
}
