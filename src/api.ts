import { invoke } from "@tauri-apps/api/core";

export const api = <T = any>(method: string, params: Record<string, unknown> = {}): Promise<T> =>
  invoke<T>("rpc", { method, params });

/** For actions where failing just means there was nothing to do, such as "focus left" at the edge. */
export const quiet = (method: string, params: Record<string, unknown> = {}) => void api(method, params).catch(() => {});
