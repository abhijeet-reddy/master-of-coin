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
   * Whether this person is mapped to the provider the group is linked to.
   *
   * Only meaningful when the group HAS a provider mapping: the server computes this
   * against the stored config, so it is `false` for every member while the group is
   * unlinked. An unlinked group pushes ungrouped and refuses nothing, so reading this
   * field without checking `config` first produces a false warning.
   */
  has_provider_mapping: boolean;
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
}

export interface ProviderGroupMember {
  external_user_id: string;
  full_name: string;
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

/** Server-derived shares for a prospective group split. The UI only displays these. */
export interface SplitGroupPreview {
  split_group_id: string;
  /** How many ways the amount divides: members plus the owner. */
  split_ways: number;
  members: SplitGroupPreviewMember[];
  /** The owner's share, which the server derives and never stores as a split row. */
  payer_amount: string;
}

export interface SplitGroupPreviewMember {
  person_id: string;
  person_name: string;
  amount: string;
}
