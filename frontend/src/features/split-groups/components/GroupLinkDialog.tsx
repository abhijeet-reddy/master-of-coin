import { useEffect, useId, useMemo, useState } from 'react';
import { Link } from 'react-router-dom';
import { toApiError } from '@/api/client';
import type { SplitGroup } from '@/api/types';
import { Button, ButtonVariant, Combobox, Dialog, ErrorState, Field, Select, Skeleton } from '@/ui';
import { activeProviders, providerLabel } from '@/features/people/lib/splitLink';
import { useMapSplitGroup } from '../hooks/useSplitGroupMutations';
import { useProviderGroups, useSplitProviders } from '../hooks/useSplitGroupQueries';
import { providerGroupOptions } from '../lib/splitGroupModel';
import { Notice, Warning } from './Notice';
import styles from './SplitGroups.module.css';

interface Props {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  group: SplitGroup;
}

/**
 * Map a MOC group onto a group that already exists on the provider.
 *
 * This is what makes the expense land in that Splitwise group instead of the
 * "Non-group expenses" bucket. Only Splitwise can list its groups; the backend
 * refuses a SplitPro mapping rather than storing one it cannot verify, so the error
 * from the group query is shown rather than an empty picker.
 */
export function GroupLinkDialog({ open, onOpenChange, group }: Props) {
  const formId = useId();
  const providersQ = useSplitProviders();
  const providers = useMemo(() => activeProviders(providersQ.data ?? []), [providersQ.data]);
  const current = group.config ?? null;
  const [providerId, setProviderId] = useState('');
  const [externalGroupId, setExternalGroupId] = useState<string | null>(null);
  const [touched, setTouched] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const map = useMapSplitGroup(group);

  useEffect(() => {
    if (providerId) return;
    const start = current?.split_provider_id ?? providers[0]?.id;
    if (start) setProviderId(start);
  }, [providerId, current, providers]);

  const groupsQ = useProviderGroups(providerId || null);
  const options = useMemo(() => providerGroupOptions(groupsQ.data), [groupsQ.data]);

  useEffect(() => {
    if (touched || !groupsQ.data) return;
    const linked =
      current && current.split_provider_id === providerId ? current.external_group_id : null;
    setExternalGroupId(linked);
  }, [groupsQ.data, current, providerId, touched]);

  // The member check the backend will run at push time, shown up front so the owner
  // can fix it here rather than discovering it when a sync is refused.
  //
  // `has_provider_mapping` is computed against the group's STORED config, so it is
  // false for every member while the group has no mapping yet. Reading it directly
  // meant the first-time link flow warned "X and Y have no provider link" about a
  // perfectly good group, on the primary happy path. So it is only meaningful once a
  // mapping exists AND the provider being picked is the one it was computed against.
  const picked = groupsQ.data?.find((g) => g.external_group_id === externalGroupId);
  const mappingIsForPickedProvider =
    !!group.config && group.config.split_provider_id === providerId;
  const missingFromProvider =
    picked && mappingIsForPickedProvider
      ? group.members.filter((m) => !m.has_provider_mapping).map((m) => m.person_name)
      : [];

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!providerId || !externalGroupId) {
      setError('Choose a provider and a group');
      return;
    }
    setError(null);
    try {
      await map.mutateAsync({
        split_provider_id: providerId,
        external_group_id: externalGroupId,
      });
      onOpenChange(false);
    } catch (err) {
      setError(toApiError(err).message);
    }
  };

  const loading = providersQ.isPending;
  const none = !loading && providers.length === 0;

  return (
    <Dialog
      open={open}
      onOpenChange={(o) => !map.isPending && onOpenChange(o)}
      title="Link to a provider group"
      description="The expense will be filed in this group instead of your non-group expenses."
      footer={
        <>
          <Button onClick={() => onOpenChange(false)} disabled={map.isPending}>
            Cancel
          </Button>
          <Button
            type="submit"
            form={formId}
            variant={ButtonVariant.Primary}
            loading={map.isPending}
            disabled={none}
          >
            Link group
          </Button>
        </>
      }
    >
      <form id={formId} className={styles.form} onSubmit={(e) => void submit(e)} noValidate>
        {none ? (
          <p className={styles.hint}>
            No Splitwise or SplitPro account is connected.{' '}
            <Link to="/settings?tab=split">Connect one in Settings</Link>.
          </p>
        ) : loading ? (
          <Skeleton lines={2} />
        ) : (
          <>
            <Field label="Provider" required>
              <Select
                value={providerId || undefined}
                onValueChange={(v) => {
                  setProviderId(v);
                  setTouched(false);
                  setExternalGroupId(null);
                }}
                options={providers.map((p) => ({
                  value: p.id,
                  label: providerLabel(p.provider_type),
                }))}
              />
            </Field>
            <Field
              label="Group"
              required
              hint={groupsQ.data ? `${options.length} groups` : undefined}
            >
              {groupsQ.error ? (
                <ErrorState
                  compact
                  error={groupsQ.error}
                  title="Could not load groups"
                  onRetry={() => void groupsQ.refetch()}
                />
              ) : !groupsQ.data ? (
                <Skeleton height={36} />
              ) : (
                <Combobox
                  value={externalGroupId}
                  onChange={(v) => {
                    setTouched(true);
                    setExternalGroupId(v);
                  }}
                  options={options}
                  placeholder="Choose a group"
                  searchPlaceholder="Search groups"
                  emptyText="No groups match"
                />
              )}
            </Field>
            {missingFromProvider.length > 0 ? (
              <Warning>
                {missingFromProvider.join(', ')} have no provider link yet, so syncing this
                group will be refused until they do.
              </Warning>
            ) : null}
          </>
        )}
        {error ? <Notice>{error}</Notice> : null}
      </form>
    </Dialog>
  );
}
