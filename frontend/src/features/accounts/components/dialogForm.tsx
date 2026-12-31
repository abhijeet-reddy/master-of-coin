/* eslint-disable react-refresh/only-export-components -- the hook and its dialog are one unit */
import { useId, type ReactNode } from 'react';
import { useForm, useWatch } from 'react-hook-form';
import { toApiError } from '@/api/client';
import { Button, ButtonVariant, Dialog, toast } from '@/ui';
import { focusFirstInvalid } from '../forms/focusFirstInvalid';
import { Notice } from './Notice';
import styles from './Accounts.module.css';

export interface DialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

/**
 * One small form in a dialog. `check` names the fields that can't be saved; `save` throws when
 * the server refuses, and its message is shown above the buttons.
 */
export function useDialogForm<V extends object>(options: {
  start: V;
  check: (v: V) => Partial<Record<keyof V, string>>;
  save: (v: V) => Promise<string>;
  onDone: () => void;
}) {
  const id = useId();
  const form = useForm<{ v: V; tried: boolean; refused: string | null }>({
    defaultValues: { v: options.start, tried: false, refused: null } as never,
  });
  const state = useWatch({ control: form.control }) as {
    v: V;
    tried: boolean;
    refused: string | null;
  };
  const set = form.setValue as (name: string, value: unknown) => void;
  const submit = form.handleSubmit(async () => {
    const v = form.getValues('v' as never) as V;
    set('refused', null);
    set('tried', true);
    if (Object.values(options.check(v)).some(Boolean)) {
      focusFirstInvalid(id);
      return;
    }
    try {
      toast.success(await options.save(v));
      options.onDone();
    } catch (e) {
      const error = toApiError(e);
      if (!error.isDeclined) set('refused', error.message);
    }
  });
  return {
    id,
    v: state.v,
    errors: (state.tried ? options.check(state.v) : {}) as Partial<Record<keyof V, string>>,
    refused: state.refused,
    saving: form.formState.isSubmitting,
    /** Merges into what is there now, so a late answer can't undo typing. */
    patch: (p: Partial<V>) => {
      set('refused', null);
      set('v', { ...(form.getValues('v' as never) as V), ...p });
    },
    submit,
  };
}

export function FormDialog({
  open,
  onOpenChange,
  title,
  description,
  save,
  form,
  children,
}: DialogProps & {
  title: string;
  description?: string;
  save: string;
  form: Pick<ReturnType<typeof useDialogForm>, 'id' | 'saving' | 'refused' | 'submit'>;
  children: ReactNode;
}) {
  return (
    <Dialog
      open={open}
      onOpenChange={(o) => !form.saving && onOpenChange(o)}
      title={title}
      description={description}
      footer={
        <>
          <Button onClick={() => onOpenChange(false)} disabled={form.saving}>
            Cancel
          </Button>
          <Button
            type="submit"
            form={form.id}
            variant={ButtonVariant.Primary}
            loading={form.saving}
          >
            {save}
          </Button>
        </>
      }
    >
      <form id={form.id} className={styles.form} noValidate onSubmit={(e) => void form.submit(e)}>
        {children}
        {form.refused ? <Notice reveal>{form.refused}</Notice> : null}
      </form>
    </Dialog>
  );
}
