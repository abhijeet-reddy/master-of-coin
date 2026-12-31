/**
 * The single HTTP client for the app.
 *
 * - Bearer token from localStorage (`auth_token`).
 * - A 401 clears the session and sends the user to `/login?from=<where they were>`.
 * - Every failure rejects with one `ApiError` shape.
 * - Every write first asks what it would change outside Master of Coin. If there is
 *   anything, it waits for the user and is sent again once confirmed (#114).
 */
import axios, { AxiosHeaders, type AxiosError, type InternalAxiosRequestConfig } from 'axios';
import { ASK, confirmWrites, EXTERNAL_WRITES_HEADER, trackAsk } from './externalWrites';
import type { ApiErrorBody } from './types/api';
import type { ConfirmationRequired } from './types/externalWrites';
import type { ChangedLink } from './types/splitLinks';
import { clearToken, getToken, isPublicPath, loginUrlFor } from './session';

export const API_BASE_URL =
  (import.meta.env.VITE_API_URL as string | undefined) || 'http://localhost:8080/api/v1';

export enum ApiErrorKind {
  Network = 'network',
  Timeout = 'timeout',
  Unauthorized = 'unauthorized',
  Forbidden = 'forbidden',
  NotFound = 'not_found',
  Conflict = 'conflict',
  Validation = 'validation',
  BadRequest = 'bad_request',
  Server = 'server',
  /** The user did not confirm what the write changes elsewhere. Nothing was saved. */
  Declined = 'declined',
  /** A choice about a split link no longer holds. Nothing was saved. */
  LinksChanged = 'links_changed',
  Unknown = 'unknown',
}

const DEFAULT_MESSAGES: Record<ApiErrorKind, string> = {
  [ApiErrorKind.Network]: 'Unable to reach the server. Check your connection.',
  [ApiErrorKind.Timeout]: 'The server took too long to respond. Try again.',
  [ApiErrorKind.Unauthorized]: 'Your session has ended. Sign in again.',
  [ApiErrorKind.Forbidden]: 'You do not have permission to do that.',
  [ApiErrorKind.NotFound]: 'That item was not found.',
  [ApiErrorKind.Conflict]: 'That conflicts with something that already exists.',
  [ApiErrorKind.Validation]: 'Some fields need attention.',
  [ApiErrorKind.BadRequest]: 'The request was not valid.',
  [ApiErrorKind.Server]: 'Something went wrong on the server. Try again later.',
  [ApiErrorKind.Declined]: 'You didn’t confirm, so nothing was changed.',
  [ApiErrorKind.LinksChanged]:
    'Something changed on the split provider since you looked. Nothing was saved.',
  [ApiErrorKind.Unknown]: 'Something went wrong. Try again.',
};

/**
 * A write that timed out may well have been processed, with only the answer lost, so
 * "Try again" could create a duplicate (#124). Never advise a blind retry for it.
 */
export const WRITE_TIMEOUT_MESSAGE =
  'The server took too long to respond, so this may already be saved. Check before trying again.';

const READ_METHODS = new Set(['get', 'head', 'options']);
const isWrite = (method: string | undefined) => !READ_METHODS.has((method ?? 'get').toLowerCase());

function kindForStatus(status: number): ApiErrorKind {
  if (status === 401) return ApiErrorKind.Unauthorized;
  if (status === 403) return ApiErrorKind.Forbidden;
  if (status === 404) return ApiErrorKind.NotFound;
  if (status === 409) return ApiErrorKind.Conflict;
  if (status === 422) return ApiErrorKind.Validation;
  if (status === 400) return ApiErrorKind.BadRequest;
  if (status >= 500) return ApiErrorKind.Server;
  return ApiErrorKind.Unknown;
}

/** The one error shape every API call rejects with. `message` is always human-readable. */
export class ApiError extends Error {
  readonly kind: ApiErrorKind;
  readonly status: number | null;
  /** Field-level messages when the server sent them (422). */
  readonly fieldErrors: Record<string, string>;
  /** The failed request could change data (anything but GET/HEAD/OPTIONS). */
  readonly wasWrite: boolean;
  /** What is on the providers now, when `kind` is `LinksChanged`. */
  changedLinks: ChangedLink[] = [];

  constructor(
    kind: ApiErrorKind,
    message: string,
    status: number | null,
    fieldErrors = {},
    wasWrite = false
  ) {
    super(message);
    this.name = 'ApiError';
    this.kind = kind;
    this.status = status;
    this.fieldErrors = fieldErrors;
    this.wasWrite = wasWrite;
  }

  /**
   * The request never got an answer. Network and Timeout are deliberately NOT one
   * kind: a network failure usually means the request never arrived, while a timeout
   * means it may have been processed. See `outcomeUnknown`.
   */
  get isNetwork(): boolean {
    return this.kind === ApiErrorKind.Network;
  }

  /** A write timed out: it may or may not have been saved, so a retry is not known safe. */
  get outcomeUnknown(): boolean {
    return this.kind === ApiErrorKind.Timeout && this.wasWrite;
  }

  /** The user said no to the confirmation, so there is nothing to report to them. */
  get isDeclined(): boolean {
    return this.kind === ApiErrorKind.Declined;
  }
}

function fieldErrorsFrom(body: ApiErrorBody | undefined): Record<string, string> {
  const out: Record<string, string> = {};
  const details = body?.details;
  if (details && typeof details === 'object') {
    for (const [k, v] of Object.entries(details)) {
      if (typeof v === 'string') out[k] = v;
      else if (Array.isArray(v) && typeof v[0] === 'string') out[k] = v[0];
    }
  }
  return out;
}

/** Normalise anything thrown by axios (or elsewhere) into an `ApiError`. */
export function toApiError(error: unknown): ApiError {
  if (error instanceof ApiError) return error;
  if (axios.isAxiosError(error)) {
    const ax = error as AxiosError<ApiErrorBody | string>;
    if (!ax.response) {
      const kind = ax.code === 'ECONNABORTED' ? ApiErrorKind.Timeout : ApiErrorKind.Network;
      const write = isWrite(ax.config?.method);
      const message =
        kind === ApiErrorKind.Timeout && write ? WRITE_TIMEOUT_MESSAGE : DEFAULT_MESSAGES[kind];
      return new ApiError(kind, message, null, {}, write);
    }
    const { status, data } = ax.response;
    const links = status === 428 && typeof data === 'object' ? data.links : undefined;
    if (links) {
      const kind = ApiErrorKind.LinksChanged;
      const changed = new ApiError(kind, DEFAULT_MESSAGES[kind], status, {}, true);
      changed.changedLinks = links;
      return changed;
    }
    const kind = kindForStatus(status);
    const body = typeof data === 'object' && data !== null ? data : undefined;
    const serverMessage = body?.error || body?.message || (typeof data === 'string' ? data : '');
    const message =
      serverMessage && serverMessage.length < 300 ? serverMessage : DEFAULT_MESSAGES[kind];
    return new ApiError(kind, message, status, fieldErrorsFrom(body));
  }
  if (error instanceof Error) return new ApiError(ApiErrorKind.Unknown, error.message, null);
  return new ApiError(ApiErrorKind.Unknown, DEFAULT_MESSAGES[ApiErrorKind.Unknown], null);
}

type UnauthorizedHandler = (loginUrl: string) => void;

/** Default: hard redirect, which also resets every in-memory cache. */
let onUnauthorized: UnauthorizedHandler = (url) => window.location.assign(url);

/** Let the app swap the redirect (e.g. for tests). */
export function setUnauthorizedHandler(handler: UnauthorizedHandler): void {
  onUnauthorized = handler;
}

/** Requests whose 401 means "wrong credentials", not "session ended". */
const CREDENTIAL_ENDPOINTS = ['/auth/login', '/auth/register', '/auth/change-password'];

export const apiClient = axios.create({
  baseURL: API_BASE_URL,
  timeout: 10_000,
  headers: { 'Content-Type': 'application/json' },
});

apiClient.interceptors.request.use((config: InternalAxiosRequestConfig) => {
  const token = getToken();
  if (token) config.headers.Authorization = `Bearer ${token}`;
  if (isWrite(config.method) && !config.headers.has(EXTERNAL_WRITES_HEADER)) {
    config.headers.set(EXTERNAL_WRITES_HEADER, ASK);
    asks.set(config, trackAsk());
  }
  return config;
});

/** Requests that asked and are still waiting for their answer. */
const asks = new WeakMap<object, () => void>();

/** The list the server wants confirmed, when that is what this error is. */
function confirmationIn(error: unknown): ConfirmationRequired | null {
  if (!axios.isAxiosError(error) || error.response?.status !== 428) return null;
  const body = error.response.data as Partial<ConfirmationRequired>;
  return body.writes ? (body as ConfirmationRequired) : null;
}

apiClient.interceptors.response.use(
  (response) => {
    asks.get(response.config)?.();
    return response;
  },
  async (error: unknown) => {
    const config = axios.isAxiosError(error) ? error.config : undefined;
    if (config) asks.get(config)?.();
    const required = confirmationIn(error);
    if (!required || !config) throw error;
    if (!(await confirmWrites(required.writes)))
      throw new ApiError(ApiErrorKind.Declined, DEFAULT_MESSAGES[ApiErrorKind.Declined], null);
    const headers = AxiosHeaders.from(config.headers);
    headers.set(EXTERNAL_WRITES_HEADER, required.confirm_with);
    return apiClient.request({ ...config, headers });
  }
);

apiClient.interceptors.response.use(
  (response) => response,
  (error: unknown) => {
    const apiError = toApiError(error);
    const url = axios.isAxiosError(error) ? (error.config?.url ?? '') : '';
    const isCredentialCall = CREDENTIAL_ENDPOINTS.some((p) => url.endsWith(p));
    if (apiError.status === 401 && !isCredentialCall) {
      clearToken();
      window.dispatchEvent(new Event('moc:session-ended'));
      if (!isPublicPath(window.location.pathname)) onUnauthorized(loginUrlFor(window.location));
    }
    return Promise.reject(apiError);
  }
);

export default apiClient;
