import { useMemo, useState } from 'react';
import { toApiError } from '@/api/client';
import { activeProviders } from '@/features/people/lib/splitLink';
import { NAME_MAX } from '../forms/splitGroupForm';
import { buildImport, importName, importRows } from '../lib/importModel';
import { listsGroups } from '../lib/splitGroupModel';
import { useImportSplitGroup } from './useSplitGroupMutations';
import { usePeople, useProviderGroups, useSplitProviders } from './useSplitGroupQueries';

interface Choices {
  /** `null` until changed: the first provider that has groups. */
  providerId: string | null;
  groupId: string | null;
  /** `null` until changed: the provider group's name. */
  name: string | null;
  /** What the user picked, by member id. */
  picks: Record<string, string>;
  error: { group?: string; name?: string; form?: string };
}

const START: Choices = { providerId: null, groupId: null, name: null, picks: {}, error: {} };

/**
 * State of the import dialog. Only what the user chose is stored; the rest follows from
 * the lists, so a list that is read again shows up in the form.
 */
export function useImportGroup(onDone: () => void) {
  const [chosen, setChosen] = useState<Choices>(START);
  const providersQ = useSplitProviders();
  const peopleQ = usePeople();
  const providers = useMemo(() => activeProviders(providersQ.data ?? []), [providersQ.data]);
  const provider =
    providers.find((p) => p.id === chosen.providerId) ??
    providers.find((p) => listsGroups(p.provider_type)) ??
    providers[0];
  const supported = !!provider && listsGroups(provider.provider_type);
  const groupsQ = useProviderGroups(supported ? provider.id : null);
  const save = useImportSplitGroup();

  const group = groupsQ.data?.find((g) => g.external_group_id === chosen.groupId);
  const rows = useMemo(
    () => (group && peopleQ.data ? importRows(group, peopleQ.data, chosen.picks) : []),
    [group, peopleQ.data, chosen.picks]
  );
  const name = chosen.name ?? (group ? importName(group) : '');

  const submit = async () => {
    if (!provider || !group) {
      setChosen((c) => ({ ...c, error: { group: 'Choose a group' } }));
      return;
    }
    const length = [...name.trim()].length;
    if (length === 0 || length > NAME_MAX) {
      const message = length === 0 ? 'Enter a name' : `At most ${NAME_MAX} characters`;
      setChosen((c) => ({ ...c, error: { name: message } }));
      return;
    }
    setChosen((c) => ({ ...c, error: {} }));
    try {
      await save.mutateAsync(buildImport(provider.id, group, name, rows));
      onDone();
    } catch (err) {
      setChosen((c) => ({ ...c, error: { form: toApiError(err).message } }));
      // The refusal may be about someone who joined or was linked since.
      void groupsQ.refetch();
      void peopleQ.refetch();
    }
  };

  return {
    providersQ,
    peopleQ,
    groupsQ,
    providers,
    provider,
    supported,
    group,
    rows,
    name,
    error: chosen.error,
    saving: save.isPending,
    submit,
    setProvider: (providerId: string) => setChosen({ ...START, providerId }),
    setGroup: (groupId: string | null) =>
      setChosen((c) => ({ ...START, providerId: c.providerId, groupId })),
    setName: (next: string) => setChosen((c) => ({ ...c, name: next, error: {} })),
    setPick: (memberId: string, pick: string) =>
      setChosen((c) => ({ ...c, picks: { ...c.picks, [memberId]: pick } })),
  };
}
