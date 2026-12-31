import { useRef, useState, type RefObject } from 'react';
import { Button, ControlSize } from '@/ui';
import type { ImportApi } from '../../hooks/useImport';
import { linkCounts } from '../../lib/importLinks';
import { LinkChoices } from './LinkChoices';
import styles from './Links.module.css';

const rowAttribute = 'data-links-row';

/** How many splits still need a choice, and a way to get to the next one. */
export function ImportLinksStatus({
  imp,
  table,
}: {
  imp: ImportApi;
  table: RefObject<HTMLElement | null>;
}) {
  const s = linkCounts(imp.rows, imp.links.parts);
  if (!s.total) return null;

  const goToNext = () => {
    const panel = [
      ...(table.current?.querySelectorAll<HTMLElement>(`[${rowAttribute}]`) ?? []),
    ].find((el) => el.getAttribute(rowAttribute) === s.next);
    const option = panel?.querySelector<HTMLElement>('input');
    // Its title is in the row above the split, so that goes to the top.
    const row = panel?.closest('tr')?.previousElementSibling;
    (row ?? panel)?.scrollIntoView({ block: 'start' });
    // On a small phone that row fills the list, and the question is what matters.
    const end = table.current?.getBoundingClientRect().bottom ?? Infinity;
    if (option && option.getBoundingClientRect().bottom > end)
      panel?.scrollIntoView({ block: 'start' });
    option?.focus({ preventScroll: true });
  };
  const soFar = [
    s.link && `${s.link} linked`,
    s.create && `${s.create} new`,
    s.local && `${s.local} MOC only`,
  ].filter(Boolean);

  return (
    <div className={styles.todo} data-open={s.open || undefined}>
      <p role="status">
        <b>
          {s.open
            ? `${s.open} ${s.open === 1 ? 'split needs' : 'splits need'} a choice on ${s.openOn}.`
            : imp.links.looking
              ? 'Looking for matches.'
              : 'Every split has a choice.'}
        </b>{' '}
        {soFar.length ? `${soFar.join(', ')}.` : null}
      </p>
      {s.open ? (
        <Button size={ControlSize.Sm} onClick={goToNext}>
          Go to the next one
        </Button>
      ) : null}
    </div>
  );
}

/** What to do with one row's split on each provider, right under the split. */
export function RowLinks({ imp, id, currency }: { imp: ImportApi; id: string; currency: string }) {
  const { parts, pick, retry } = imp.links;
  const [unfolded, setUnfolded] = useState<string | null>(null);
  const ref = useRef<HTMLDivElement>(null);
  const mine = parts[id];
  if (!mine?.length) return null;
  /** The button that had the focus goes when a question folds or unfolds. */
  const focusSoon = (what: string) =>
    requestAnimationFrame(() => ref.current?.querySelector<HTMLElement>(what)?.focus());
  return (
    <div ref={ref} className={styles.rowLinks} {...{ [rowAttribute]: id }}>
      {mine.map((part) => (
        <LinkChoices
          key={part.provider}
          part={part}
          currency={currency}
          folded={!!part.value && unfolded !== part.provider}
          onUnfold={() => {
            setUnfolded(part.provider);
            focusSoon('input:checked');
          }}
          onFold={() => {
            setUnfolded(null);
            focusSoon('button');
          }}
          onChange={(choice) => {
            pick(id, part, choice);
            // Stays open while the keyboard goes through the options.
            setUnfolded(part.provider);
          }}
          onRetry={retry}
        />
      ))}
    </div>
  );
}
