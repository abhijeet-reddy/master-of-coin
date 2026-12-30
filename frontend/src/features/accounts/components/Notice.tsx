import type { ReactNode } from 'react';
import { CircleAlert, Info, TriangleAlert } from 'lucide-react';
import { useReveal } from '@/lib/useReveal';
import { NoticeKind } from './noticeKind';
import styles from './Accounts.module.css';

const ICON = {
  [NoticeKind.Error]: CircleAlert,
  [NoticeKind.Warn]: TriangleAlert,
  [NoticeKind.Info]: Info,
};

/**
 * Inline message in a dialog or panel. The icon and words carry the meaning.
 * `reveal` scrolls it into view when it appears.
 */
export function Notice({
  kind = NoticeKind.Error,
  reveal = false,
  children,
}: {
  kind?: NoticeKind;
  reveal?: boolean;
  children: ReactNode;
}) {
  const Icon = ICON[kind];
  const ref = useReveal<HTMLParagraphElement>(reveal);
  return (
    <p
      ref={ref}
      className={`${styles.notice} ${styles[kind]}`}
      role={kind === NoticeKind.Error ? 'alert' : 'status'}
    >
      <Icon aria-hidden />
      <span>{children}</span>
    </p>
  );
}
