/** The sync wizard state machine: 4 steps of picks from a drift report, then the POST /sync items. */
import { SyncAction, type DriftReport, type SyncItem } from '@/api/types';
import { expenseKey, transactionKey } from './driftModel';

export enum WizardStep {
  Drifted = 0,
  MissingExternal = 1,
  MissingLocal = 2,
  Review = 3,
}

export const WIZARD_STEPS = [
  { step: WizardStep.Drifted, label: 'Drifted' },
  { step: WizardStep.MissingExternal, label: 'Missing on provider' },
  { step: WizardStep.MissingLocal, label: 'Missing locally' },
  { step: WizardStep.Review, label: 'Review' },
] as const;

export interface WizardState {
  step: WizardStep;
  /** `transactionKey` to push or pull */
  drifted: ReadonlyMap<string, SyncAction>;
  /** `transactionKey`s to push */
  missingExternal: ReadonlySet<string>;
  /** `expenseKey`s to pull */
  missingLocal: ReadonlySet<string>;
}

export type WizardAction =
  | { type: 'next' }
  | { type: 'back' }
  | { type: 'goto'; step: WizardStep }
  | { type: 'pickDrifted'; id: string; action: SyncAction }
  | { type: 'clearDrifted'; id: string }
  | { type: 'allDrifted'; report: DriftReport; on: boolean }
  | { type: 'toggleExternal'; id: string; on: boolean }
  | { type: 'allExternal'; ids: readonly string[]; on: boolean }
  | { type: 'toggleLocal'; id: string; on: boolean }
  | { type: 'allLocal'; ids: readonly string[]; on: boolean }
  | { type: 'reset' };

export const initialWizard = (): WizardState => ({
  step: WizardStep.Drifted,
  drifted: new Map(),
  missingExternal: new Set(),
  missingLocal: new Set(),
});

const clamp = (n: number): WizardStep =>
  Math.max(WizardStep.Drifted, Math.min(WizardStep.Review, n)) as WizardStep;

function toggled(set: ReadonlySet<string>, ids: readonly string[], on: boolean): Set<string> {
  const next = new Set(set);
  for (const id of ids) {
    if (on) next.add(id);
    else next.delete(id);
  }
  return next;
}

export function wizardReducer(s: WizardState, a: WizardAction): WizardState {
  switch (a.type) {
    case 'next':
      return { ...s, step: clamp(s.step + 1) };
    case 'back':
      return { ...s, step: clamp(s.step - 1) };
    case 'goto':
      return { ...s, step: clamp(a.step) };
    case 'pickDrifted': {
      const next = new Map(s.drifted);
      next.set(a.id, a.action);
      return { ...s, drifted: next };
    }
    case 'clearDrifted': {
      const next = new Map(s.drifted);
      next.delete(a.id);
      return { ...s, drifted: next };
    }
    case 'allDrifted': {
      if (!a.on) return { ...s, drifted: new Map() };
      // Select all defaults to pull, keeping any choice already made.
      const next = new Map(s.drifted);
      for (const d of a.report.drifted) {
        const key = transactionKey(d);
        if (!next.has(key)) next.set(key, SyncAction.PULL);
      }
      return { ...s, drifted: next };
    }
    case 'toggleExternal':
      return { ...s, missingExternal: toggled(s.missingExternal, [a.id], a.on) };
    case 'allExternal':
      return { ...s, missingExternal: toggled(s.missingExternal, a.ids, a.on) };
    case 'toggleLocal':
      return { ...s, missingLocal: toggled(s.missingLocal, [a.id], a.on) };
    case 'allLocal':
      return { ...s, missingLocal: toggled(s.missingLocal, a.ids, a.on) };
    case 'reset':
      return initialWizard();
  }
}

/** Steps with nothing in them are shown but can be skipped straight past. */
export function stepCount(report: DriftReport, step: WizardStep): number {
  switch (step) {
    case WizardStep.Drifted:
      return report.drifted.length;
    case WizardStep.MissingExternal:
      return report.missing_on_external.length;
    case WizardStep.MissingLocal:
      return report.missing_on_local.length;
    case WizardStep.Review:
      return 0;
  }
}

/** The first step that has items, so the wizard does not open on an empty list. */
export function firstStep(report: DriftReport): WizardStep {
  const hit = [WizardStep.Drifted, WizardStep.MissingExternal, WizardStep.MissingLocal].find(
    (s) => stepCount(report, s) > 0
  );
  return hit ?? WizardStep.Review;
}

/**
 * Drifted items carry both ids; missing-on-provider always pushes; missing-locally always pulls.
 * Pulls of drifted items go first, so a transaction pulled from one provider and pushed to
 * another is pushed as it is after the pull.
 */
export function buildSyncItems(s: WizardState, report: DriftReport): SyncItem[] {
  const provider = (type?: string) => (type ? { provider_type: type } : {});
  const drifted = (action: SyncAction): SyncItem[] =>
    report.drifted
      .filter((d) => s.drifted.get(transactionKey(d)) === action)
      .map((d) => ({
        action,
        transaction_id: d.transaction_id,
        external_expense_id: d.external_expense_id,
        ...provider(d.provider_type),
      }));
  return [
    ...drifted(SyncAction.PULL),
    ...drifted(SyncAction.PUSH),
    ...report.missing_on_external
      .filter((m) => s.missingExternal.has(transactionKey(m)))
      .map((m) => ({
        action: SyncAction.PUSH,
        transaction_id: m.transaction_id,
        ...provider(m.provider_type),
      })),
    ...report.missing_on_local
      .filter((m) => s.missingLocal.has(expenseKey(m)))
      .map((m) => ({
        action: SyncAction.PULL,
        external_expense_id: m.external_expense_id,
        ...provider(m.provider_type),
      })),
  ];
}

export function selectionCounts(s: WizardState): { total: number; push: number; pull: number } {
  let push = s.missingExternal.size;
  let pull = s.missingLocal.size;
  for (const p of s.drifted.values()) {
    if (p === SyncAction.PUSH) push++;
    else pull++;
  }
  return { total: push + pull, push, pull };
}
