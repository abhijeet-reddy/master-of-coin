import { zodResolver } from '@hookform/resolvers/zod';
import { useForm } from 'react-hook-form';
import { toApiError } from '@/api/client';
import type { SplitGroup } from '@/api/types';
import {
  splitGroupDefaults,
  splitGroupSchema,
  type SplitGroupFormValues,
} from '../forms/splitGroupForm';
import { useSaveSplitGroup } from './useSplitGroupMutations';

/** Add or edit a split group. A failed save shows its message at the top of the form. */
export function useSplitGroupForm(group: SplitGroup | undefined, onSaved: () => void) {
  const save = useSaveSplitGroup(group);
  const form = useForm<SplitGroupFormValues>({
    resolver: zodResolver(splitGroupSchema),
    defaultValues: splitGroupDefaults(group),
  });
  const submit = form.handleSubmit(async (values) => {
    try {
      await save.mutateAsync(values);
      onSaved();
    } catch (err) {
      form.setError('root', { message: toApiError(err).message });
    }
  });
  return { form, submit, saving: save.isPending, creating: !group };
}
