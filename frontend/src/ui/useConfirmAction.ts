import { useState } from 'react';
import { toApiError } from '@/api/client';

/** Runs an async confirm; exposes pending state and the error message, never throws. */
export function useConfirmAction(onConfirm: () => unknown, onDone: () => void) {
  const [state, setState] = useState<{ pending: boolean; error: string | null }>({
    pending: false,
    error: null,
  });

  const run = async () => {
    setState({ pending: true, error: null });
    try {
      await onConfirm();
      setState({ pending: false, error: null });
      onDone();
    } catch (err) {
      // Declining the list of outside changes leaves this dialog as it was.
      const declined = toApiError(err).isDeclined;
      const message = err instanceof Error ? err.message : 'That did not work.';
      setState({ pending: false, error: declined ? null : message });
    }
  };

  const reset = () => setState({ pending: false, error: null });
  return { ...state, run, reset };
}
