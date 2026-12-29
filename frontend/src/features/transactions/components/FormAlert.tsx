import { useEffect, useRef, type ReactNode } from 'react';
import { CircleAlert, Info, TriangleAlert } from 'lucide-react';
import { AlertKind } from './alertKind';
import styles from './dialogs/Dialogs.module.css';

const ICON = { error: CircleAlert, warn: TriangleAlert, info: Info } as const;

/**
 * Inline message inside a form or dialog. The icon and words carry the meaning.
 * `reveal` scrolls it into view when it appears, for a message that answers a button
 * outside the scrolling area (#259).
 */
export function FormAlert({
  kind = AlertKind.Error,
  reveal = false,
  children,
}: {
  kind?: AlertKind;
  reveal?: boolean;
  children: ReactNode;
}) {
  const Icon = ICON[kind];
  const ref = useRef<HTMLParagraphElement>(null);

  useEffect(() => {
    if (reveal) ref.current?.scrollIntoView({ block: 'nearest' });
  }, [reveal]);

  return (
    <p ref={ref} className={styles[kind]} role={kind === AlertKind.Error ? 'alert' : 'status'}>
      <Icon aria-hidden />
      <span>{children}</span>
    </p>
  );
}
