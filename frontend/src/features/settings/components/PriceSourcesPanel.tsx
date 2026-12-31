import { useId, useState } from 'react';
import { useForm } from 'react-hook-form';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { toApiError } from '@/api/client';
import { deletePriceKey, listPriceSources, setPriceKey } from '@/api/holdings';
import { keys } from '@/api/keys';
import { PriceSourceType, type PriceSource } from '@/api/types';
import { usePreferences } from '@/lib/preferences';
import {
  Badge,
  Button,
  ButtonVariant,
  ConfirmDialog,
  ControlSize,
  Dialog,
  Field,
  Input,
  Panel,
  PanelState,
  Skeleton,
  toast,
  Tone,
} from '@/ui';
import { Notice } from './Notice';
import styles from './Settings.module.css';

const INFO: Partial<Record<PriceSourceType, { blurb: string; signUp: string }>> = {
  [PriceSourceType.Eodhd]: {
    blurb:
      'Main source. Closing prices of stocks, funds and coins. The free plan allows 20 lookups a day.',
    signUp: 'https://eodhd.com/register',
  },
  [PriceSourceType.AlphaVantage]: {
    blurb: 'Optional. Asked when EODHD has no price. The free plan allows 25 lookups a day.',
    signUp: 'https://www.alphavantage.co/support/#api-key',
  },
};

/** The user's own keys for market prices, used by accounts valued by units. */
export function PriceSourcesPanel() {
  const query = useQuery({ queryKey: keys.priceSources, queryFn: listPriceSources });
  return (
    <Panel title="Market prices" flush>
      <PanelState
        query={query}
        skeleton={
          <div className={styles.row}>
            <Skeleton lines={3} height={12} />
          </div>
        }
      >
        {(list) => (
          <ul className={`${styles.list} moc-stagger`}>
            {list.map((s) => (
              <PriceSourceRow key={s.source} source={s} />
            ))}
          </ul>
        )}
      </PanelState>
    </Panel>
  );
}

enum Open {
  None,
  Key,
  Remove,
}

function PriceSourceRow({ source: s }: { source: PriceSource }) {
  const { fmt } = usePreferences();
  const qc = useQueryClient();
  const [open, setOpen] = useState(Open.None);
  const remove = useMutation({
    mutationFn: () => deletePriceKey(s.source),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: keys.priceSources });
      void qc.invalidateQueries({ queryKey: keys.accounts.all });
      toast.success(`${s.name} key removed`);
    },
  });
  return (
    <li className={styles.row}>
      <div className={styles.rowMain}>
        <span className={styles.rowTitle}>
          <span>{s.name}</span>
          <Badge tone={s.has_key ? Tone.Pos : Tone.Neutral}>
            {s.has_key ? 'Key added' : 'No key'}
          </Badge>
        </span>
        <span className={styles.rowSub}>
          {s.has_key && s.added_at ? `Added ${fmt.date(s.added_at)}` : INFO[s.source]?.blurb}
        </span>
      </div>
      <div className={styles.rowActions}>
        {s.has_key ? (
          <Button
            size={ControlSize.Sm}
            variant={ButtonVariant.Danger}
            aria-label={`Remove the ${s.name} key`}
            onClick={() => setOpen(Open.Remove)}
          >
            Remove
          </Button>
        ) : null}
        <Button
          size={ControlSize.Sm}
          variant={s.has_key ? ButtonVariant.Secondary : ButtonVariant.Primary}
          aria-label={`${s.has_key ? 'Replace' : 'Add'} the ${s.name} key`}
          onClick={() => setOpen(Open.Key)}
        >
          {s.has_key ? 'Replace key' : 'Add key'}
        </Button>
      </div>
      <PriceKeyDialog
        source={s}
        open={open === Open.Key}
        onOpenChange={(o) => setOpen(o ? Open.Key : Open.None)}
      />
      <ConfirmDialog
        open={open === Open.Remove}
        onOpenChange={(o) => setOpen(o ? Open.Remove : Open.None)}
        title={`Remove the ${s.name} key?`}
        confirmLabel="Remove"
        onConfirm={() => remove.mutateAsync()}
      >
        No more prices are fetched from {s.name}. Prices you already have stay.
      </ConfirmDialog>
    </li>
  );
}

function PriceKeyDialog({
  source: s,
  open,
  onOpenChange,
}: {
  source: PriceSource;
  open: boolean;
  onOpenChange: (open: boolean) => void;
}) {
  const formId = useId();
  const qc = useQueryClient();
  const form = useForm({ defaultValues: { api_key: '' } });
  const { errors, isSubmitting } = form.formState;
  const change = (o: boolean) => {
    if (isSubmitting) return;
    form.reset();
    onOpenChange(o);
  };
  const submit = form.handleSubmit(async ({ api_key }) => {
    try {
      qc.setQueryData(keys.priceSources, await setPriceKey(s.source, api_key.trim()));
      void qc.invalidateQueries({ queryKey: keys.accounts.all });
      toast.success(`${s.name} key saved`);
      form.reset();
      onOpenChange(false);
    } catch (e) {
      form.setError('root', { message: toApiError(e).message });
    }
  });
  return (
    <Dialog
      open={open}
      onOpenChange={change}
      title={`${s.name} key`}
      description="The key is checked, then stored encrypted. It is used only for your accounts."
      footer={
        <>
          <Button onClick={() => change(false)} disabled={isSubmitting}>
            Cancel
          </Button>
          <Button
            type="submit"
            form={formId}
            variant={ButtonVariant.Primary}
            loading={isSubmitting}
          >
            Save key
          </Button>
        </>
      }
    >
      <form id={formId} className={styles.form} noValidate onSubmit={(e) => void submit(e)}>
        <Field
          label="API key"
          required
          error={errors.api_key?.message}
          hint={
            <>
              Get one with a free account at{' '}
              <a
                className={styles.link}
                href={INFO[s.source]?.signUp}
                target="_blank"
                rel="noreferrer"
              >
                {s.name}
              </a>
              .
            </>
          }
        >
          <Input
            type="password"
            autoComplete="off"
            {...form.register('api_key', {
              validate: (v) => !!v.trim() || 'API key is required',
            })}
          />
        </Field>
        {errors.root?.message ? <Notice reveal>{errors.root.message}</Notice> : null}
      </form>
    </Dialog>
  );
}
