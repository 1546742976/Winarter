import { invoke } from "@tauri-apps/api/core";
export const rpc = <T>(op: string, fields: object = {}) =>
  invoke<T>("rpc", { req: { op, ...fields } });
export const frame = (action: string) => invoke("window_action", { action });
