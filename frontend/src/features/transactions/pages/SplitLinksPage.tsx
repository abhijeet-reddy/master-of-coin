import { Link } from 'react-router-dom';
import type { WaitingLink, WaitingReason } from '@/api/types';
import { providerLabel } from '@/features/people/lib/splitLink';
import { DateStyle } from '@/lib/format';
import { usePreferences } from '@/lib/preferences';
import {
  Badge,
  Button,
  ButtonVariant,
  EmptyState,
  Money,
  Panel,
  PanelState,
  SignDisplay,
  Skeleton,
  Tone,
} from '@/ui';
import { LinkChoices } from '../components/links/LinkChoices';
import styles from '../components/links/Links.module.css';
import { useSplitLinksReview } from '../hooks/useSplitLinksReview';

const BADGE: Record<WaitingReason, { label: string; tone: Tone }> = {
  not_asked: { label: 'Not asked', tone: Tone.Neutral },
  unreachable: { label: 'Not checked', tone: Tone.Neutral },
  link_failed: { label: 'Last try failed', tone: Tone.Crit },
  changed: { label: 'Edited since', tone: Tone.Neutral },
};

function whyItWaits({ reason, detail, provider_type }: WaitingLink): string {
  const provider = providerLabel(provider_type);
  switch (reason) {
    case 'not_asked':
      return `It was saved without saying what to do on ${provider}.`;
    case 'unreachable':
      return `${provider} could not be reached when it was saved.`;
    case 'link_failed':
      return detail ?? `${provider} did not accept it.`;
    case 'changed':
      return 'It was edited after you chose, so the choice may no longer fit.';
  }
}

/** `/transactions/links`: splits saved here that nobody said what to do with elsewhere. */
export function SplitLinksPage() {
  const review = useSplitLinksReview();
  const total = review.rows?.length ?? 0;
  const ready = review.answers.length;
  return (
    <div className={styles.page}>
      <p className={styles.intro}>
        These splits are saved here and were not sent anywhere. Pick what to do with each one. A
        single exact match is already picked for you, and so is a new entry when nothing is like it.
      </p>
      <Panel title="Waiting for you" flush>
        <PanelState
          query={{
            data: review.rows,
            isPending: review.query.isPending,
            error: review.query.error,
            refetch: () => void review.query.refetch(),
          }}
          skeleton={<Skeleton height={160} />}
          empty={(rows) =>
            rows.length ? null : (
              <EmptyState
                title="Nothing to review"
                description="Splits land here when nobody could be asked, or when Splitwise or SplitPro could not be reached."
              />
            )
          }
        >
          {(rows) => (
            <ul className={`${styles.list} moc-stagger`}>
              {rows.map(({ link, part }) => (
                <li key={link.id} className={styles.row}>
                  <WaitingTransaction link={link} />
                  <LinkChoices
                    part={part}
                    currency={link.currency}
                    onRetry={review.retry}
                    onChange={(choice) => review.pick(link.id, part.now?.seen, choice)}
                  />
                </li>
              ))}
            </ul>
          )}
        </PanelState>
      </Panel>
      {total ? (
        <div className={styles.bar}>
          <span role="status">
            {ready} of {total} picked
          </span>
          <Button
            variant={ButtonVariant.Primary}
            disabled={!ready}
            loading={review.saving}
            onClick={review.save}
          >
            {ready === 1 ? 'Save 1 choice' : `Save ${ready} choices`}
          </Button>
        </div>
      ) : null}
    </div>
  );
}

function WaitingTransaction({ link }: { link: WaitingLink }) {
  const { fmt } = usePreferences();
  const badge = BADGE[link.reason];
  const people = link.people.join(', ');
  return (
    <div className={styles.tx}>
      <div className={styles.txHead}>
        <h3 className={styles.txTitle}>
          <Link to={`/transactions/${link.transaction_id}`}>{link.title}</Link>
        </h3>
        <span className={styles.txAmt}>
          <Money
            amount={link.amount}
            currency={link.currency}
            sign={SignDisplay.Always}
            converted={null}
          />
        </span>
      </div>
      <p className={styles.reason}>
        {fmt.date(link.date, DateStyle.Medium)},{' '}
        {link.is_debt ? `paid by ${people}` : `${link.account_name}, with ${people}`}
      </p>
      <Badge tone={badge.tone}>{badge.label}</Badge>
      <p className={styles.reason}>{whyItWaits(link)}</p>
    </div>
  );
}
