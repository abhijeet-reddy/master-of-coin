/**
 * Confirming writes outside Master of Coin (#114).
 *
 * The client asks the server on every write (`X-External-Writes: ask`). When the server
 * answers with a list, the request waits here until the user has confirmed or declined it.
 * No feature takes part in this, so none can forget to.
 */
import type { ExternalWrite } from './types/externalWrites';

export const EXTERNAL_WRITES_HEADER = 'X-External-Writes';
export const ASK = 'ask';
/** Alone it confirms nothing: a request that turns out to write elsewhere is refused. */
export const CONFIRMED = 'confirmed';

/** Longest a list waits for other requests that may add to it. */
const GATHER_MS = 1500;

interface Waiting {
  writes: ExternalWrite[];
  answer: (confirmed: boolean) => void;
}

export interface ConfirmationView {
  open: boolean;
  /** Kept while the dialog closes, so it doesn't empty on the way out. */
  writes: ExternalWrite[];
}

let view: ConfirmationView = { open: false, writes: [] };
let shown: Waiting[] = [];
let waiting: Waiting[] = [];
let asking = 0;
let timer: ReturnType<typeof setTimeout> | undefined;
const listeners = new Set<() => void>();

function set(next: ConfirmationView) {
  view = next;
  listeners.forEach((fn) => fn());
}

function show() {
  clearTimeout(timer);
  timer = undefined;
  if (view.open || !waiting.length) return;
  shown = waiting;
  waiting = [];
  set({ open: true, writes: shown.flatMap((w) => w.writes) });
}

/** Requests sent together (undoing a bulk delete) are confirmed together. */
function showWhenGathered() {
  if (view.open || !waiting.length) return;
  if (asking === 0) show();
  else timer ??= setTimeout(show, GATHER_MS);
}

/** Count a request that asks. Call the returned function once it has its answer. */
export function trackAsk(): () => void {
  asking++;
  let done = false;
  return () => {
    if (done) return;
    done = true;
    asking--;
    // After the caller has handled the answer, which may add a list of its own.
    setTimeout(showWhenGathered, 0);
  };
}

/** Show the list; resolves to whether the user confirmed it. */
export function confirmWrites(writes: ExternalWrite[]): Promise<boolean> {
  return new Promise((answer) => {
    waiting.push({ writes, answer });
    showWhenGathered();
  });
}

export function answerConfirmation(confirmed: boolean): void {
  if (!view.open) return;
  const answered = shown;
  shown = [];
  set({ ...view, open: false });
  answered.forEach((w) => w.answer(confirmed));
  showWhenGathered();
}

export const confirmationStore = {
  subscribe(this: void, fn: () => void) {
    listeners.add(fn);
    return () => listeners.delete(fn);
  },
  getSnapshot: () => view,
};
