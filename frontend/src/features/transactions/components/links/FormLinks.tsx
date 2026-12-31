import { useState, type RefObject } from 'react';
import type { ChangedLink, SplitProviderType } from '@/api/types';
import { providerLabel } from '@/features/people/lib/splitLink';
import { Button, ButtonVariant, Dialog } from '@/ui';
import type { FormLinks as Links } from '../../hooks/useFormLinks';
import {
  isOpen,
  LinkState,
  saveSummary,
  type LinkChoice,
  type LinkPart,
} from '../../lib/linkChoices';
import { LinkChoices } from './LinkChoices';
import styles from './Links.module.css';

/** The questions of the transaction form, under the split. */
export function FormLinks({
  links,
  currency,
  innerRef,
}: {
  links: Links;
  currency: string;
  innerRef: RefObject<HTMLDivElement | null>;
}) {
  if (!links.parts.length) return null;
  return (
    <div
      ref={innerRef}
      className={styles.stack}
      tabIndex={-1}
      role="group"
      aria-label="Splitwise and SplitPro"
    >
      {links.parts.map((part) => (
        <LinkChoices
          key={part.provider}
          part={part}
          currency={currency}
          missing={links.missing}
          onRetry={links.retry}
          onChange={(choice) => links.pick(part.provider, choice)}
        />
      ))}
    </div>
  );
}

/** Beside Save: the split fields can end below the fold, so what saving does is said here. */
export function SaveSummary({ parts, onOpen }: { parts: LinkPart[]; onOpen: () => void }) {
  const text = saveSummary(parts);
  if (!text) return null;
  return (
    <button
      type="button"
      className={styles.summary}
      data-open={parts.some(isOpen) || undefined}
      onClick={onOpen}
    >
      {text}
    </button>
  );
}

type Choices = Partial<Record<SplitProviderType, LinkChoice>>;

const WHY: Record<ChangedLink['why'], (provider: string) => string> = {
  gone: (provider) =>
    `The entry you picked on ${provider} was deleted, changed or linked to another transaction.`,
  changed: (provider) => `Something changed on ${provider} since you looked.`,
};

/** Asks again when a provider changed between the look and the save. Nothing is saved yet. */
export function ChangedLinksDialog({
  changed,
  parts,
  currency,
  onCancel,
  onSave,
}: {
  changed: ChangedLink[];
  parts: LinkPart[];
  currency: string;
  onCancel: () => void;
  onSave: (choices: Choices) => void;
}) {
  const [picked, setPicked] = useState<Choices>({});
  const [missing, setMissing] = useState(false);
  const asked = changed.map(
    (now): LinkPart => ({
      provider: now.provider_type,
      state: LinkState.Ready,
      now,
      value: picked[now.provider_type] ?? now.preselected,
      who: parts.find((p) => p.provider === now.provider_type)?.who ?? '',
    })
  );
  const save = () => {
    if (asked.some(isOpen)) return setMissing(true);
    onSave(Object.fromEntries(asked.map((p) => [p.provider, p.value])) as Choices);
  };
  const reasons = changed.map((c) => WHY[c.why](providerLabel(c.provider_type))).join(' ');

  return (
    <Dialog
      open
      onOpenChange={(open) => !open && onCancel()}
      title="Confirm outside changes"
      description={`${reasons} Nothing is saved until you confirm.`}
      footer={
        <>
          <Button onClick={onCancel}>Cancel</Button>
          <Button variant={ButtonVariant.Primary} onClick={save}>
            Save
          </Button>
        </>
      }
    >
      <div className={styles.stack}>
        {asked.map((part) => (
          <LinkChoices
            key={part.provider}
            part={part}
            currency={currency}
            missing={missing}
            onChange={(choice) => setPicked((s) => ({ ...s, [part.provider]: choice }))}
          />
        ))}
      </div>
    </Dialog>
  );
}
