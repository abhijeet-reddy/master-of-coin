import { apiClient, toApiError } from './client';
import type {
  ImportSplitGroupRequest,
  ProviderGroup,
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

/** Create a group from one that exists on a provider, linked to it. */
export async function importSplitGroup(data: ImportSplitGroupRequest): Promise<SplitGroup> {
  const response = await apiClient.post<SplitGroup>('/split-groups/import', data);
  return response.data;
}

/** Create the group on a provider with the same members, and link it. */
export async function createProviderGroup(id: string, providerId: string): Promise<SplitGroup> {
  const response = await apiClient.post<SplitGroup>(`/split-groups/${id}/provider-group`, {
    split_provider_id: providerId,
  });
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
export async function setSplitGroupMembers(id: string, personIds: string[]): Promise<SplitGroup> {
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
