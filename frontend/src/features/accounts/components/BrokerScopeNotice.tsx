import { Notice } from './Notice';
import { NoticeKind } from './noticeKind';

/** Which Trading 212 accounts a key can sync. Shown wherever a key is entered. */
export function BrokerScopeNotice() {
  return (
    <Notice kind={NoticeKind.Info}>
      Trading 212 syncs Invest and Stocks ISA accounts only. If this is a crypto account, don&apos;t
      connect it: value it by its units instead.
    </Notice>
  );
}
