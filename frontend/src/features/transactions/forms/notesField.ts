/** The notes field shared by the transaction and transfer forms. */
import { z } from 'zod';

/** The server's limit on a transaction's or transfer's notes. */
export const NOTES_MAX = 1000;

/**
 * Counted the way the server counts what is sent: trimmed, and in whole characters, where
 * `.length` would count an emoji twice and refuse notes the server takes.
 */
const fits = (v: string) => Array.from(v.trim()).length <= NOTES_MAX;

export const notesField = z.string().refine(fits, `Keep notes to ${NOTES_MAX} characters or fewer`);
