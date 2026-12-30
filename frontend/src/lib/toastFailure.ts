import { toApiError } from '@/api/client';
import { toast } from '@/ui/toastStore';

/** Say that an action failed, unless the user declined to confirm it: they know. */
export function toastFailure(title: string, error: unknown, description?: string): void {
  const e = toApiError(error);
  if (e.isDeclined) return;
  toast.error(title, { description: description ?? e.message });
}
