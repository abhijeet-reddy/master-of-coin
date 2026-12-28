import { useState } from 'react';
import { toApiError } from '@/api/client';
import type { Transaction } from '@/api/types';
import { Button, ButtonVariant, Dialog } from '@/ui';
import {
  buildConvertRequest,
  createsCounterpart,
  emptyCounterpart,
  type CounterpartDraft,
} from '../../forms/transferForm';
import { useConvertToTransfer } from '../../hooks/useTxMutations';
import { FormAlert } from '../FormAlert';
import { CounterpartFields } from './CounterpartFields';
import styles from './Dialogs.module.css';

interface Props {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  tx: Transaction;
}

/**
 * Turn one transaction into a transfer: link an existing transaction on the other
 * account as the second leg, or create a new one.
 */
export function ConvertDialog({ open, onOpenChange, tx }: Props) {
  const convert = useConvertToTransfer();
  const [draft, setDraft] = useState<CounterpartDraft>(emptyCounterpart);
  const [error, setError] = useState<string | null>(null);
  const linking = !draft.createNew && !!draft.candidateId;
  const canSubmit = !!draft.accountId && (linking || createsCounterpart(draft));

  const submit = async () => {
    setError(null);
    try {
      await convert.mutateAsync({ id: tx.id, req: buildConvertRequest(draft) });
      onOpenChange(false);
    } catch (err) {
      setError(toApiError(err).message);
    }
  };

  return (
    <Dialog
      open={open}
      onOpenChange={(o) => !convert.isPending && onOpenChange(o)}
      title="Convert to transfer"
      description={
        Number(tx.amount) > 0
          ? 'This credit will be recorded as money transferred from the account you pick.'
          : 'This debit will be recorded as money transferred to the account you pick.'
      }
      footer={
        <>
          <Button onClick={() => onOpenChange(false)} disabled={convert.isPending}>
            Cancel
          </Button>
          <Button
            variant={ButtonVariant.Primary}
            onClick={() => void submit()}
            disabled={!canSubmit}
            loading={convert.isPending}
          >
            {linking ? 'Link transactions' : 'Convert'}
          </Button>
        </>
      }
    >
      <div className={styles.form}>
        <CounterpartFields
          tx={{ id: tx.id, amount: String(tx.amount), date: tx.date }}
          ownAccountId={tx.account_id}
          value={draft}
          onChange={(patch) => setDraft((d) => ({ ...d, ...patch }))}
        />
        {error ? <FormAlert>{error}</FormAlert> : null}
      </div>
    </Dialog>
  );
}
