/**
 * The way back from Zerodha's sign-in page. The server reads the units, then redirects to
 * the account with `?zerodha=<outcome>`.
 */
export const ZERODHA_PARAM = 'zerodha';

export interface ZerodhaReturn {
  ok: boolean;
  title: string;
  description: string;
}

const failed = (description: string, title = "Couldn't connect Zerodha"): ZerodhaReturn => ({
  ok: false,
  title,
  description,
});

const OUTCOME: Record<string, ZerodhaReturn> = {
  connected: {
    ok: true,
    title: 'Units read from Zerodha',
    description: 'Prices update every day. Sign in again after you buy or sell.',
  },
  not_read: failed(
    'You are signed in, but the units could not be read. Try again in a few minutes.',
    "Couldn't read your units"
  ),
  cancelled: failed('The sign-in was not finished. Start it again when you are ready.'),
  expired: failed('The sign-in took too long or its link was changed. Start it again.'),
  key_refused: failed(
    'Zerodha refused the API key and secret. Check both in your Zerodha app, then enter them again.'
  ),
  other_client: failed(
    'You signed in with another Zerodha client ID than before. Sign in with the first one, or disconnect your Zerodha accounts.'
  ),
  duplicate: failed('Another account already follows these holdings. Disconnect it first.'),
  unavailable: failed('Zerodha did not answer. Try again in a few minutes.'),
};

/** What to tell the user, or null when they are not coming back from Zerodha. */
export function readZerodhaReturn(search: string): ZerodhaReturn | null {
  const outcome = new URLSearchParams(search).get(ZERODHA_PARAM);
  if (outcome === null) return null;
  return OUTCOME[outcome] ?? failed('Something went wrong. Try again.');
}

/** The same query string without the outcome. */
export function withoutZerodhaReturn(search: string): string {
  const params = new URLSearchParams(search);
  params.delete(ZERODHA_PARAM);
  const rest = params.toString();
  return rest ? `?${rest}` : '';
}
