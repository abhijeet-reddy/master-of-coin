import { ArrowRight, CircleHelp } from 'lucide-react';
import { Link } from 'react-router-dom';
import { useWaitingLinks } from '../../hooks/useSplitLinksReview';
import styles from './Links.module.css';

/** On the Transactions page while something waits, and gone when nothing does. */
export function WaitingLinksNotice() {
  const { data } = useWaitingLinks();
  if (!data?.length) return null;
  return (
    <Link to="/transactions/links" className={styles.notice}>
      <CircleHelp aria-hidden />
      <span>
        {data.length === 1 ? '1 split waits' : `${data.length} splits wait`} for you to say what to
        do on Splitwise or SplitPro.
      </span>
      <b>
        Review
        <ArrowRight aria-hidden />
      </b>
    </Link>
  );
}
