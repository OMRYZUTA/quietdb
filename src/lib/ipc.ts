// Transport to the Rust core. Inside the desktop app this is Tauri IPC; in a
// plain browser (development) it is the HTTP dev bridge behind Vite's proxy.
// Both reach the same `App::dispatch`, so the UI cannot tell the difference.

import type { AppError } from "./types";

export const inTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

export class CallError extends Error implements AppError {
  kind: AppError["kind"];
  constructor(e: AppError) {
    super(e.message);
    this.kind = e.kind;
  }
}

function toAppError(e: unknown): AppError {
  if (e && typeof e === "object" && "message" in e && "kind" in e) return e as AppError;
  return { kind: "transport", message: e instanceof Error ? e.message : String(e) };
}

export async function call<T>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
  if (inTauri) {
    const { invoke } = await import("@tauri-apps/api/core");
    try {
      return await invoke<T>("call", { cmd, args });
    } catch (e) {
      throw new CallError(toAppError(e));
    }
  }
  let res: Response;
  try {
    res = await fetch(`/api/${cmd}`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(args),
    });
  } catch (e) {
    throw new CallError(toAppError(e));
  }
  const body = await res.json().catch(() => null);
  if (!res.ok) throw new CallError(toAppError(body ?? { kind: "transport", message: res.statusText }));
  return body as T;
}

export function errorMessage(e: unknown): string {
  return toAppError(e).message;
}

export async function copyText(text: string): Promise<void> {
  if (inTauri) {
    const { writeText } = await import("@tauri-apps/plugin-clipboard-manager");
    await writeText(text);
  } else {
    await navigator.clipboard.writeText(text);
  }
}

/** Native save dialog in the app; a path prompt in the browser. */
export async function pickSavePath(defaultName: string, extensions: string[]): Promise<string | null> {
  if (inTauri) {
    const { save } = await import("@tauri-apps/plugin-dialog");
    return await save({ defaultPath: defaultName, filters: [{ name: extensions[0].toUpperCase(), extensions }] });
  }
  return window.prompt("Save to path", `/tmp/${defaultName}`);
}

export async function pickOpenPath(extensions: string[]): Promise<string | null> {
  if (inTauri) {
    const { open } = await import("@tauri-apps/plugin-dialog");
    const r = await open({ multiple: false, directory: false, filters: [{ name: "CSV", extensions }] });
    return typeof r === "string" ? r : null;
  }
  return window.prompt("CSV file path", "/tmp/data.csv");
}

/** Polls a background job until it finishes. */
export async function waitJob<T>(
  id: string,
  onProgress: (rows: number) => void,
): Promise<import("./types").JobStatus<T>> {
  for (;;) {
    const st = await call<import("./types").JobStatus<T>>("job_status", { id });
    onProgress(st.rows);
    if (st.state !== "running") return st;
    await new Promise((r) => setTimeout(r, 150));
  }
}
