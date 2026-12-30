import { z } from 'zod';
import type { SplitGroup } from '@/api/types';
import type { UpdateSplitGroupData } from '@/api/splitGroups';

export const NAME_MAX = 100;

export const splitGroupSchema = z.object({
  name: z.string().trim().min(1, 'Enter a name').max(NAME_MAX, `At most ${NAME_MAX} characters`),
  /**
   * People in the group, one row each. The owner is implicit and is never listed.
   *
   * Rows are objects because `useFieldArray` drops empty strings from a plain string
   * array every time a row is added or removed (#292).
   *
   * No `.default([])`: a default makes the schema's INPUT type optional, which no
   * longer matches the resolver's output type and breaks `useForm`'s inference. The
   * form always supplies an array, so the default bought nothing.
   */
  members: z.array(z.object({ person_id: z.string().min(1, 'Pick a person') })),
});

export type SplitGroupFormValues = z.infer<typeof splitGroupSchema>;

export function splitGroupDefaults(group?: SplitGroup): SplitGroupFormValues {
  return {
    name: group?.name ?? '',
    members: group?.members.map((m) => ({ person_id: m.person_id })) ?? [],
  };
}

/** The picked people, as the API takes them. */
export function memberIds(v: SplitGroupFormValues): string[] {
  return v.members.map((m) => m.person_id);
}

export interface SplitGroupCreate {
  name: string;
  person_ids?: string[];
}

export function buildSplitGroupCreate(v: SplitGroupFormValues): SplitGroupCreate {
  const out: SplitGroupCreate = { name: v.name.trim() };
  if (v.members.length > 0) out.person_ids = memberIds(v);
  return out;
}

/** Only the name goes through the rename endpoint; members have their own call. */
export function buildSplitGroupUpdate(
  v: SplitGroupFormValues,
  before: SplitGroup
): UpdateSplitGroupData {
  const out: UpdateSplitGroupData = {};
  if (v.name.trim() !== before.name) out.name = v.name.trim();
  return out;
}

/** Whether the membership in the form differs from what is stored. */
export function membersChanged(v: SplitGroupFormValues, before: SplitGroup): boolean {
  const next = memberIds(v).sort();
  const prev = before.members.map((m) => m.person_id).sort();
  return next.length !== prev.length || next.some((id, i) => id !== prev[i]);
}
