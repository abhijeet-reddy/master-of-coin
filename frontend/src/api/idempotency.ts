/**
 * Idempotency keys for creates that must not run twice (#124).
 *
 * A timed-out create may have been saved with only the answer lost. Resending the
 * SAME body with the SAME key lets the server answer with the row it already made
 * instead of writing a duplicate. A changed body is a different request and gets a
 * fresh key.
 */

export interface PendingCreate {
  key: string;
  /** The exact body the key was issued for. */
  fingerprint: string;
}

/** 128 random bits as hex. `crypto.randomUUID` needs a secure context; this does not. */
export function newIdempotencyKey(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  return Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');
}

/** Reuse the previous attempt's key when the body is unchanged, otherwise issue a new one. */
export function keyForAttempt(
  previous: PendingCreate | null,
  body: unknown,
  newKey: () => string = newIdempotencyKey
): PendingCreate {
  const fingerprint = JSON.stringify(body);
  if (previous && previous.fingerprint === fingerprint) return previous;
  return { key: newKey(), fingerprint };
}
