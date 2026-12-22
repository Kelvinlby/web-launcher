export class ApiError extends Error {
  status: number;
  /** Seconds to wait, from a 429. */
  retryAfter: number;
  constructor(status: number, message: string, retryAfter = 0) {
    super(message);
    this.status = status;
    this.retryAfter = retryAfter;
  }
}

const unreachable = "The server did not answer. Check your connection and that Web Launcher is running.";

let unauthorized = () => {};
/** Called on every 401. The session may only have lost its login, or a password was wrong: the listener finds out. */
export function onUnauthorized(listener: () => void) {
  unauthorized = listener;
}

function fallback(status: number): string {
  if (status === 401) return "You are signed out. Sign in again.";
  if (status === 403) return "The server refused this. Reload the page and try again.";
  if (status === 413) return "This file is too big.";
  if (status === 429) return "Too many attempts. Wait a moment and try again.";
  if (status === 502 || status === 503 || status === 504) return unreachable;
  return `Something went wrong on the server (error ${status}). Try again.`;
}

export function errorFrom(status: number, body: string, retryAfter: string | null): ApiError {
  let message = "";
  try {
    const error = JSON.parse(body)?.error;
    if (typeof error === "string") message = error;
  } catch {
    // A proxy in front of the daemon answers with HTML, which is not for the user.
  }
  return new ApiError(status, message || fallback(status), Math.max(0, Number(retryAfter) || 0));
}

async function request<T>(method: string, path: string, body?: unknown): Promise<T> {
  let response: Response, text: string;
  try {
    response = await fetch(path, {
      method,
      headers: method === "GET" ? {} : { "content-type": "application/json" },
      body: method === "GET" ? undefined : JSON.stringify(body ?? {}),
    });
    text = await response.text();
  } catch {
    throw new ApiError(0, unreachable);
  }
  if (!response.ok) {
    if (response.status === 401) unauthorized();
    throw errorFrom(response.status, text, response.headers.get("retry-after"));
  }
  if (!text) return undefined as T;
  try {
    return JSON.parse(text);
  } catch {
    throw new ApiError(response.status, "The server sent an answer this page does not understand. Reload the page.");
  }
}

export const get = <T>(path: string) => request<T>("GET", path);
export const post = <T>(path: string, body?: unknown) => request<T>("POST", path, body);
export const put = <T>(path: string, body: unknown) => request<T>("PUT", path, body);
export const patch = <T>(path: string, body: unknown) => request<T>("PATCH", path, body);
export const del = <T>(path: string) => request<T>("DELETE", path);

/** fetch cannot report upload progress, XMLHttpRequest can. */
export function upload<T>(path: string, file: File, onProgress: (part: number) => void, signal: AbortSignal): Promise<T> {
  return new Promise((resolve, reject) => {
    const xhr = new XMLHttpRequest();
    xhr.open("POST", path);
    xhr.setRequestHeader("content-type", "application/java-archive");
    xhr.upload.onprogress = (e) => e.lengthComputable && onProgress(e.loaded / e.total);
    xhr.onload = () => {
      if (xhr.status >= 200 && xhr.status < 300) return resolve(JSON.parse(xhr.responseText));
      if (xhr.status === 401) unauthorized();
      reject(errorFrom(xhr.status, xhr.responseText, xhr.getResponseHeader("retry-after")));
    };
    xhr.onerror = () => reject(new ApiError(0, unreachable));
    xhr.onabort = () => reject(new ApiError(0, "Upload cancelled."));
    signal.addEventListener("abort", () => xhr.abort());
    xhr.send(file);
  });
}

export const messageOf = (error: unknown) => (error instanceof Error ? error.message : String(error));
