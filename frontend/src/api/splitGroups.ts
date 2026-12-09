import { apiClient, toApiError } from './client';
import type {
  ProviderGroup,
  SplitGroupPreview,
  SetSplitGroupConfigRequest,
  SplitGroup,
  SplitGroupConfig,
} from './types';

/** Fields a rename can change. Declared here, matching `api/people.ts`. */
export interface UpdateSplitGroupData {
  name?: string;
}

/** All of the user's split groups, name-ordered. */
export async function getSplitGroups(): Promise<SplitGroup[]> {
  const response = await apiClient.get<SplitGroup[]>('/split-groups');
  return response.data;
}

export async function getSplitGroup(id: string): Promise<SplitGroup> {
  const response = await apiClient.get<SplitGroup>(`/split-groups/${id}`);
  return response.data;
}

export async function createSplitGroup(data: {
  name: string;
  person_ids?: string[];
}): Promise<SplitGroup> {
  const response = await apiClient.post<SplitGroup>('/split-groups', data);
  return response.data;
}

export async function updateSplitGroup(
  id: string,
  data: UpdateSplitGroupData
): Promise<SplitGroup> {
  const response = await apiClient.put<SplitGroup>(`/split-groups/${id}`, data);
  return response.data;
}

export async function deleteSplitGroup(id: string): Promise<void> {
  await apiClient.delete(`/split-groups/${id}`);
}

/**
 * Replace a group's membership wholesale.
 *
 * Whole-set rather than add/remove, so an edit cannot be left half-applied. Already
 * created splits on past transactions are deliberately untouched by this.
 */
export async function setSplitGroupMembers(
  id: string,
  personIds: string[]
): Promise<SplitGroup> {
  const response = await apiClient.put<SplitGroup>(`/split-groups/${id}/members`, {
    person_ids: personIds,
  });
  return response.data;
}

/** The group's provider mapping, or null when it has none. */
export async function getSplitGroupConfig(id: string): Promise<SplitGroupConfig | null> {
  try {
    const response = await apiClient.get<SplitGroupConfig>(`/split-groups/${id}/config`);
    return response.data;
  } catch (err) {
    // A group with no mapping is normal, not an error: it still pre-fills split rows.
    if (toApiError(err).status === 404) return null;
    throw err;
  }
}

export async function setSplitGroupConfig(
  id: string,
  config: SetSplitGroupConfigRequest
): Promise<SplitGroupConfig> {
  const response = await apiClient.put<SplitGroupConfig>(`/split-groups/${id}/config`, config);
  return response.data;
}

export async function deleteSplitGroupConfig(id: string): Promise<void> {
  await apiClient.delete(`/split-groups/${id}/config`);
}

/**
 * The groups that exist on a provider, so a mapping can be picked from a list.
 *
 * Only Splitwise can answer this. SplitPro has no group-listing procedure this client
 * can call, so the backend returns a 400 for it rather than an empty list.
 */
export async function getProviderGroups(providerId: string): Promise<ProviderGroup[]> {
  const response = await apiClient.get<ProviderGroup[]>(
    `/integrations/providers/${providerId}/groups`
  );
  return response.data;
}

/**
 * Server-derived shares for a prospective group split.
 *
 * The UI performs no share arithmetic: all calculation happens on the backend and the
 * client only displays it. This is how the dialog can show what a split WILL be before
 * the transaction is saved without re-implementing the rule -- which it used to do, and
 * which drifted from the server by a cent on about 1% of amounts.
 */
export async function getSplitGroupPreview(
  id: string,
  amount: number
): Promise<SplitGroupPreview> {
  const response = await apiClient.get<SplitGroupPreview>(`/split-groups/${id}/preview`, {
    params: { amount },
  });
  return response.data;
}
