/** Looking for the expense a split may already be on, and answering what waits (#365). */
import { apiClient } from './client';
import { CONFIRMED, EXTERNAL_WRITES_HEADER } from './externalWrites';
import type {
  ResolvedLink,
  ResolveLink,
  RowMatches,
  SplitMatchRow,
  WaitingLink,
  WaitingMatches,
} from './types';

/** Reading a provider can take several pages. */
const LOOK_UP_MS = 30_000;
/** Each new entry is one request to the provider, one after the other. */
const RESOLVE_MS = 120_000;

/** Find similar expenses for transactions that are not saved yet. */
export async function getSplitMatches(rows: SplitMatchRow[]): Promise<RowMatches[]> {
  const response = await apiClient.post<{ rows: RowMatches[] }>(
    '/split-matches',
    { rows },
    // It only reads, so there is nothing to ask about first.
    { timeout: LOOK_UP_MS, headers: { [EXTERNAL_WRITES_HEADER]: CONFIRMED } }
  );
  return response.data.rows;
}

/** What waits. Asks no provider. */
export async function getWaitingLinks(): Promise<WaitingLink[]> {
  const response = await apiClient.get<WaitingLink[]>('/split-links');
  return response.data;
}

/** What the providers have for everything that waits. `fresh` asks them again. */
export async function getWaitingMatches(fresh: boolean): Promise<WaitingMatches[]> {
  const response = await apiClient.get<WaitingMatches[]>('/split-links/matches', {
    timeout: LOOK_UP_MS,
    params: fresh ? { fresh } : undefined,
  });
  return response.data;
}

/** Answer many at once. One that fails doesn't undo the others. */
export async function resolveLinks(links: ResolveLink[]): Promise<ResolvedLink[]> {
  const response = await apiClient.post<ResolvedLink[]>(
    '/split-links/resolve',
    { links },
    { timeout: RESOLVE_MS }
  );
  return response.data;
}
