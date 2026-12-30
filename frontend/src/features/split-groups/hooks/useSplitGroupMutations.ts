import { useMutation, useQueryClient, type QueryClient } from '@tanstack/react-query';
import { toast } from '@/ui';
import { keys } from '@/api/keys';
import {
  createProviderGroup,
  createSplitGroup,
  deleteSplitGroup,
  deleteSplitGroupConfig,
  importSplitGroup,
  setSplitGroupConfig,
  setSplitGroupMembers,
  updateSplitGroup,
} from '@/api/splitGroups';
import type { SetSplitGroupConfigRequest, SplitGroup, SplitProvider } from '@/api/types';
import { providerLabel } from '@/features/people/lib/splitLink';
import { toastFailure } from '@/lib/toastFailure';
import {
  buildSplitGroupCreate,
  buildSplitGroupUpdate,
  memberIds,
  membersChanged,
  type SplitGroupFormValues,
} from '../forms/splitGroupForm';

function refresh(qc: QueryClient) {
  void qc.invalidateQueries({ queryKey: keys.splitGroups.all });
}

/**
 * Save a group: create, or rename plus replace membership.
 *
 * Membership goes through its own endpoint, so an edit that changes both the name and
 * the members is two calls. The rename runs first; if membership then fails, the group
 * still exists with its new name rather than being left half-created.
 */
export function useSaveSplitGroup(before: SplitGroup | undefined) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async (v: SplitGroupFormValues): Promise<SplitGroup> => {
      if (!before) return createSplitGroup(buildSplitGroupCreate(v));

      const update = buildSplitGroupUpdate(v, before);
      let saved = before;
      if (Object.keys(update).length > 0) {
        saved = await updateSplitGroup(before.id, update);
      }
      if (membersChanged(v, before)) {
        saved = await setSplitGroupMembers(before.id, memberIds(v));
      }
      return saved;
    },
    onSuccess: (saved) => {
      refresh(qc);
      if (before) qc.setQueryData(keys.splitGroups.detail(saved.id), saved);
      toast.success(before ? 'Group saved' : 'Group added', { description: saved.name });
    },
  });
}

export function useImportSplitGroup() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: importSplitGroup,
    onSuccess: (group) => {
      refresh(qc);
      // It can add people and link them.
      void qc.invalidateQueries({ queryKey: keys.people.all });
      toast.success('Group imported', { description: group.name });
    },
  });
}

/** Create the group on a provider. The confirmation of outside changes lists it first. */
export function useCreateProviderGroup(group: SplitGroup) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (provider: SplitProvider) => createProviderGroup(group.id, provider.id),
    onSuccess: (_v, provider) => {
      const label = providerLabel(provider.provider_type);
      toast.success(`Group created on ${label}`, { description: group.name });
    },
    onError: (err) => toastFailure('Could not create the group', err),
    // Also after an error: the answer may be lost with the group created and linked.
    onSettled: () => refresh(qc),
  });
}

export function useDeleteSplitGroup() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (group: SplitGroup) => deleteSplitGroup(group.id),
    onSuccess: (_v, group) => {
      qc.removeQueries({ queryKey: keys.splitGroups.detail(group.id) });
      refresh(qc);
      // Transactions keep their splits and simply lose the label, so the ledger
      // views need refreshing but nothing was destroyed.
      void qc.invalidateQueries({ queryKey: keys.transactions.all });
      toast.success('Group deleted', { description: group.name });
    },
  });
}

export function useMapSplitGroup(group: SplitGroup) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (config: SetSplitGroupConfigRequest) => setSplitGroupConfig(group.id, config),
    onSuccess: () => {
      refresh(qc);
      void qc.invalidateQueries({ queryKey: keys.splitGroups.detail(group.id) });
      toast.success('Group linked', { description: group.name });
    },
  });
}

export function useUnmapSplitGroup(group: SplitGroup) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: () => deleteSplitGroupConfig(group.id),
    onSuccess: () => {
      refresh(qc);
      void qc.invalidateQueries({ queryKey: keys.splitGroups.detail(group.id) });
      toast.success('Group unlinked', { description: group.name });
    },
  });
}
