import { lazy, Suspense, useMemo, useState, type ReactNode } from 'react';
import {
  SplitGroupDialog,
  SplitGroupDialogsContext,
  type SplitGroupDialogsApi,
  type SplitGroupDialogState,
} from '../hooks/splitGroupDialogs';
import { DeleteSplitGroupDialog } from './DeleteSplitGroupDialog';

const SplitGroupFormDialog = lazy(() =>
  import('./SplitGroupFormDialog').then((m) => ({ default: m.SplitGroupFormDialog }))
);
const ImportGroupDialog = lazy(() =>
  import('./ImportGroupDialog').then((m) => ({ default: m.ImportGroupDialog }))
);
const GroupLinkDialog = lazy(() =>
  import('./GroupLinkDialog').then((m) => ({ default: m.GroupLinkDialog }))
);

/** Hosts every split group dialog once; closing keeps state so the exit animation plays. */
export function SplitGroupDialogsProvider({ children }: { children: ReactNode }) {
  const [state, setState] = useState<SplitGroupDialogState | null>(null);
  const api = useMemo<SplitGroupDialogsApi>(() => {
    const show = (s: Omit<SplitGroupDialogState, 'open' | 'seq'>) =>
      setState((prev) => ({ ...s, open: true, seq: (prev?.seq ?? 0) + 1 }));
    return {
      openCreate: () => show({ kind: SplitGroupDialog.Form }),
      openImport: () => show({ kind: SplitGroupDialog.Import }),
      openEdit: (group) => show({ kind: SplitGroupDialog.Form, group }),
      confirmDelete: (group, onDone) => show({ kind: SplitGroupDialog.Delete, group, onDone }),
      openLink: (group) => show({ kind: SplitGroupDialog.Link, group }),
    };
  }, []);
  const onOpenChange = (open: boolean) => {
    if (!open) setState((s) => (s ? { ...s, open: false } : s));
  };
  const key = state ? `${state.kind}:${state.seq}` : '';
  const g = state?.group;

  return (
    <SplitGroupDialogsContext.Provider value={api}>
      {children}
      <Suspense fallback={null}>
        {state?.kind === SplitGroupDialog.Form ? (
          <SplitGroupFormDialog key={key} open={state.open} onOpenChange={onOpenChange} group={g} />
        ) : null}
        {state?.kind === SplitGroupDialog.Import ? (
          <ImportGroupDialog key={key} open={state.open} onOpenChange={onOpenChange} />
        ) : null}
        {state?.kind === SplitGroupDialog.Link && g ? (
          <GroupLinkDialog key={key} open={state.open} onOpenChange={onOpenChange} group={g} />
        ) : null}
      </Suspense>
      {state?.kind === SplitGroupDialog.Delete && g ? (
        <DeleteSplitGroupDialog
          key={key}
          open={state.open}
          onOpenChange={onOpenChange}
          group={g}
          onDeleted={state.onDone}
        />
      ) : null}
    </SplitGroupDialogsContext.Provider>
  );
}
