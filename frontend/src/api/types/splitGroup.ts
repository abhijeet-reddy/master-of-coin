// Split group types
//
// A split group is a named set of people a transaction can be split by, mapped onto
// a group that already exists on a split provider so the pushed expense lands there
// rather than in the provider's ungrouped bucket.

import type { SplitProviderType } from './splitIntegration';

/** One member of a split group. */
export interface SplitGroupMember {
  person_id: string;
  person_name: string;
  /**
   * Whether this person can be pushed to the split provider.
   *
   * For a linked group: mapped to the provider in the stored config. For an unlinked
   * group: mapped to any provider at all. Either way, `false` means the sync of a split
   * with this person is refused.
   */
  has_provider_mapping: boolean;
  /** The provider this person is linked to; absent when they are not linked. */
  split_provider_id?: string;
}

/** The group's mapping onto a provider group. */
export interface SplitGroupConfigInfo {
  split_provider_id: string;
  provider_type: SplitProviderType;
  external_group_id: string;
}

export interface SplitGroup {
  id: string;
  user_id: string;
  name: string;
  members: SplitGroupMember[];
  /**
   * How many ways an equal split divides: members PLUS the owner.
   *
   * Sent by the server so the UI never re-derives the "+1" and gets it wrong. A group
   * of four members splits five ways, because the owner pays a share too.
   */
  split_ways: number;
  config?: SplitGroupConfigInfo;
  transaction_count: number;
  created_at: string;
  updated_at: string;
}

/** A group as it exists on the provider, offered so a mapping can be picked. */
export interface ProviderGroup {
  external_group_id: string;
  name: string;
  members: ProviderGroupMember[];
  /** Your split groups that are linked to this one. */
  split_groups: NamedRef[];
}

export interface ProviderGroupMember {
  external_user_id: string;
  full_name: string;
  is_you: boolean;
  /** The people linked to this member. More than one only when two were linked by hand. */
  people: NamedRef[];
}

export interface NamedRef {
  id: string;
  name: string;
}

/** What a member of a provider group becomes when it is imported. */
export enum ImportAction {
  LINK = 'link',
  CREATE = 'create',
  LEAVE_OUT = 'leave_out',
}

export type ImportMember = { external_user_id: string } & (
  | { action: ImportAction.LINK; person_id: string }
  | { action: ImportAction.CREATE; name: string }
  | { action: ImportAction.LEAVE_OUT }
);

/** POST /split-groups/import */
export interface ImportSplitGroupRequest {
  split_provider_id: string;
  external_group_id: string;
  name: string;
  /** Everyone in the provider group except you. */
  members: ImportMember[];
}

/** PUT /split-groups/:id/config */
export interface SetSplitGroupConfigRequest {
  split_provider_id: string;
  external_group_id: string;
}

export interface SplitGroupConfig {
  id: string;
  split_group_id: string;
  split_provider_id: string;
  provider_type: SplitProviderType;
  external_group_id: string;
  created_at: string;
  updated_at: string;
}
