import { useId } from 'react';
import { CircleSlash, CloudOff, ExternalLink, LoaderCircle, RotateCw } from 'lucide-react';
import type { MatchSuggestion } from '@/api/types';
import { providerLabel } from '@/features/people/lib/splitLink';
import { DateStyle, toNumber } from '@/lib/format';
import { usePreferences } from '@/lib/preferences';
import { Badge, Button, ButtonVariant, ControlSize, cx, Money, SignDisplay, Tone } from '@/ui';
import {
  choicesTitle,
  chosenOf,
  LinkState,
  reasonText,
  whoLine,
  type LinkChoice,
  type LinkPart,
} from '../../lib/linkChoices';
import dialogs from '../dialogs/Dialogs.module.css';
import styles from './Links.module.css';

export interface LinkChoicesProps {
  part: LinkPart;
  /** The split's own currency, which differences are in. */
  currency: string;
  onChange: (choice: LinkChoice) => void;
  onRetry?: () => void;
  /** A save was refused because this is still open. */
  missing?: boolean;
  /** One line with what was picked, for a list of many. */
  folded?: boolean;
  onUnfold?: () => void;
  onFold?: () => void;
}

/** Asks whether a split is already on one provider. Used wherever a split can be saved. */
export function LinkChoices({
  part,
  currency,
  onChange,
  onRetry,
  missing,
  folded,
  onUnfold,
  onFold,
}: LinkChoicesProps) {
  const name = useId();
  const provider = providerLabel(part.provider);
  const { now, value } = part;

  if (part.state === LinkState.Down)
    return (
      <div className={styles.box} data-tone="warn" role="status">
        <p className={styles.line}>
          <CloudOff aria-hidden />
          <span>
            <b>{provider} can&apos;t be reached, so it wasn&apos;t checked.</b> You can still save.
            Nothing is sent, and this waits in Links to review.
          </span>
        </p>
        {onRetry ? (
          <Button size={ControlSize.Sm} icon={<RotateCw />} onClick={onRetry}>
            Check again
          </Button>
        ) : null}
      </div>
    );
  if (part.state === LinkState.Blocked)
    return (
      <div className={styles.box} data-tone="warn" role="status">
        <p className={styles.line}>
          <CircleSlash aria-hidden />
          <span>
            <b>This can&apos;t be sent to {provider}.</b> {now?.message}
          </span>
        </p>
      </div>
    );
  if (!now)
    return (
      <div className={styles.box} role="status">
        <p className={styles.line}>
          <LoaderCircle className={styles.spin} aria-hidden />
          <span>Looking on {provider}</span>
        </p>
      </div>
    );

  if (folded && value)
    return (
      <div className={cx(styles.box, styles.folded)}>
        <p className={styles.result}>
          <Outcome part={part} currency={currency} />
        </p>
        <Button
          size={ControlSize.Sm}
          variant={ButtonVariant.Ghost}
          aria-label={`Change what happens on ${provider}`}
          onClick={onUnfold}
        >
          Change
        </Button>
      </div>
    );

  const title = choicesTitle(now);
  return (
    <div className={styles.box} data-tone={value ? undefined : missing ? 'crit' : 'warn'}>
      <div className={styles.top}>
        <h3 className={styles.title}>{title}</h3>
        {!value ? (
          <Badge tone={Tone.Warn}>Pick one</Badge>
        ) : onFold ? (
          <Button size={ControlSize.Sm} variant={ButtonVariant.Ghost} onClick={onFold}>
            Done
          </Button>
        ) : null}
      </div>
      {now.not_compared > 0 ? (
        <p className={styles.result}>
          {now.not_compared === 1 ? '1 entry' : `${now.not_compared} entries`} from around that day
          could not be compared, so look on {provider} before adding a new one.
        </p>
      ) : null}
      <div className={dialogs.candidates} role="radiogroup" aria-label={title}>
        {now.suggestions.map((s) => (
          <Candidate
            key={s.expense_id}
            suggestion={s}
            currency={currency}
            group={name}
            checked={value?.action === 'link' && value.expense_id === s.expense_id}
            onPick={() => onChange({ action: 'link', expense_id: s.expense_id })}
          />
        ))}
        <div className={dialogs.otherChoices}>
          <label className={cx(dialogs.candidate, styles.opt)}>
            <input
              type="radio"
              name={name}
              checked={value?.action === 'create'}
              onChange={() => onChange({ action: 'create' })}
            />
            <span>
              Create a new entry
              <span className={styles.sub}>{part.who} will see it</span>
            </span>
          </label>
          <label className={cx(dialogs.candidate, styles.opt)}>
            <input
              type="radio"
              name={name}
              checked={value?.action === 'local'}
              onChange={() => onChange({ action: 'local' })}
            />
            <span>
              Keep in MOC only
              <span className={styles.sub}>Nothing is sent</span>
            </span>
          </label>
        </div>
      </div>
      <p className={styles.result} role="status">
        {value ? (
          <Outcome part={part} currency={currency} />
        ) : missing ? (
          <span className={styles.crit}>Pick what to do on {provider}, then save.</span>
        ) : (
          'Not picked for you, because it isn’t a single exact match.'
        )}
      </p>
    </div>
  );
}

function Candidate({
  suggestion: s,
  currency,
  group,
  checked,
  onPick,
}: {
  suggestion: MatchSuggestion;
  currency: string;
  group: string;
  checked: boolean;
  onPick: () => void;
}) {
  const { fmt } = usePreferences();
  const title = s.title || 'Untitled';
  return (
    <div className={styles.candidate}>
      <label className={cx(dialogs.candidate, styles.opt)}>
        <input type="radio" name={group} checked={checked} onChange={onPick} />
        <span className={dialogs.candTitle}>
          Link to {title}
          <span className={styles.sub}>
            {fmt.date(s.date, DateStyle.Medium)}.{' '}
            {whoLine(s.people, (amount) => fmt.money(amount, s.currency))}
          </span>
          <span className={styles.why}>
            {s.exact ? <Badge tone={Tone.Pos}>Exact match</Badge> : null}
            {s.reasons.map((r) => (
              <Badge key={r.kind} tone={Tone.Warn}>
                {reasonText(r, s.currency, (amount) => fmt.money(amount, currency))}
              </Badge>
            ))}
          </span>
        </span>
        <span className={styles.amt}>
          <Money amount={s.cost} currency={s.currency} sign={SignDisplay.Never} converted={null} />
        </span>
      </label>
      {s.expense_url ? (
        <a className={styles.open} href={s.expense_url} target="_blank" rel="noreferrer">
          <ExternalLink aria-hidden />
          <span className="sr-only">Open {title} in a new tab</span>
        </a>
      ) : null}
    </div>
  );
}

/** What saving does outside MOC, in one sentence. */
function Outcome({ part, currency }: { part: LinkPart; currency: string }) {
  const { fmt } = usePreferences();
  const provider = providerLabel(part.provider);
  if (part.value?.action === 'local') return <>Stays in MOC. {provider} is not touched.</>;
  if (part.value?.action === 'create')
    return (
      <>
        Adds a new entry on {provider} for {part.who}.
      </>
    );
  const s = chosenOf(part);
  if (!s) return null;
  const title = s.title || 'Untitled';
  const amount = s.reasons.find((r) => r.kind === 'amount');
  if (amount)
    return (
      <>
        Links to {title} on {provider}. Both amounts stay as they are, and the{' '}
        {fmt.money(Math.abs(toNumber(amount.difference)), currency)} difference is accepted.
      </>
    );
  if (!s.exact)
    return (
      <>
        Links to {title} on {provider}. Both sides stay as they are, and the difference is accepted.
      </>
    );
  return (
    <>
      Links to {title} on {provider}. Nothing new is added there.
    </>
  );
}
