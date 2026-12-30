import { useId } from 'react';
import { Link } from 'react-router-dom';
import { Button, ButtonVariant, Combobox, Dialog, ErrorState, Field, Select, Skeleton } from '@/ui';
import { providerLabel } from '@/features/people/lib/splitLink';
import { useImportGroup } from '../hooks/useImportGroup';
import { importableGroups } from '../lib/importModel';
import { ImportGroupMembers } from './ImportGroupMembers';
import { Notice } from './Notice';
import styles from './SplitGroups.module.css';

interface Props {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

/** Create a split group from a group that exists on Splitwise, linked to it (#326). */
export function ImportGroupDialog({ open, onOpenChange }: Props) {
  const formId = useId();
  const f = useImportGroup(() => onOpenChange(false));
  const label = f.provider ? providerLabel(f.provider.provider_type) : '';
  const failed = f.providersQ.error ?? f.peopleQ.error;

  return (
    <Dialog
      open={open}
      onOpenChange={(o) => !f.saving && onOpenChange(o)}
      title="Import a group"
      description="Makes a split group from one you already have, linked so its expenses file there."
      footer={
        <>
          <Button onClick={() => onOpenChange(false)} disabled={f.saving}>
            Cancel
          </Button>
          <Button
            type="submit"
            form={formId}
            variant={ButtonVariant.Primary}
            loading={f.saving}
            disabled={!f.supported || !f.groupsQ.data || !f.peopleQ.data}
          >
            Import group
          </Button>
        </>
      }
    >
      <form
        id={formId}
        className={styles.form}
        onSubmit={(e) => {
          e.preventDefault();
          void f.submit();
        }}
        noValidate
      >
        {failed ? (
          <ErrorState
            compact
            error={failed}
            title="Could not load your people and providers"
            onRetry={() => {
              void f.providersQ.refetch();
              void f.peopleQ.refetch();
            }}
          />
        ) : !f.providersQ.data || !f.peopleQ.data ? (
          <Skeleton lines={2} />
        ) : !f.provider ? (
          <p className={styles.hint}>
            No Splitwise account is connected.{' '}
            <Link to="/settings?tab=split">Connect one in Settings</Link>.
          </p>
        ) : (
          <>
            {f.providers.length > 1 ? (
              <Field label="Provider" required>
                <Select
                  value={f.provider.id}
                  onValueChange={f.setProvider}
                  options={f.providers.map((p) => ({
                    value: p.id,
                    label: providerLabel(p.provider_type),
                  }))}
                />
              </Field>
            ) : null}
            {f.supported ? (
              <Field label={`${label} group`} required error={f.error.group}>
                {f.groupsQ.error ? (
                  <ErrorState
                    compact
                    error={f.groupsQ.error}
                    title="Could not load groups"
                    onRetry={() => void f.groupsQ.refetch()}
                  />
                ) : !f.groupsQ.data ? (
                  <Skeleton height={36} />
                ) : (
                  <Combobox
                    value={f.group?.external_group_id ?? null}
                    onChange={f.setGroup}
                    options={importableGroups(f.groupsQ.data)}
                    placeholder="Choose a group"
                    searchPlaceholder="Search groups"
                    emptyText="No groups match"
                  />
                )}
              </Field>
            ) : (
              <p className={styles.hint}>
                Importing is not supported for {label}: it does not share its list of groups.
              </p>
            )}
            {f.group ? <ImportGroupMembers form={f} provider={label} /> : null}
          </>
        )}
        {f.error.form ? <Notice reveal>{f.error.form}</Notice> : null}
      </form>
    </Dialog>
  );
}
