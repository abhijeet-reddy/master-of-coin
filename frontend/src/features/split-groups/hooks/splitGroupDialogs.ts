import { createContext, useContext } from 'react';
import type { SplitGroup } from '@/api/types';

export enum SplitGroupDialog {
  Form = 'form',
  Import = 'import',
  Delete = 'delete',
  Link = 'link',
}

export interface SplitGroupDialogState {
  kind: SplitGroupDialog;
  open: boolean;
  group?: SplitGroup;
  onDone?: () => void;
  seq: number;
}

export interface SplitGroupDialogsApi {
  openCreate: () => void;
  openImport: () => void;
  openEdit: (group: SplitGroup) => void;
  confirmDelete: (group: SplitGroup, onDeleted?: () => void) => void;
  openLink: (group: SplitGroup) => void;
}

export const SplitGroupDialogsContext = createContext<SplitGroupDialogsApi | null>(null);

export function useSplitGroupDialogs(): SplitGroupDialogsApi {
  const ctx = useContext(SplitGroupDialogsContext);
  if (!ctx) throw new Error('useSplitGroupDialogs needs a <SplitGroupDialogsProvider>');
  return ctx;
}
