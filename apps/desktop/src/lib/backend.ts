import { invoke, type InvokeArgs, type InvokeOptions } from "@tauri-apps/api/core";
import { isTauri } from "./platform";

export function backend<T>(
  command: string,
  args?: InvokeArgs,
  dev?: () => T | Promise<T>,
  options?: InvokeOptions
): Promise<T> {
  if (isTauri) return invoke<T>(command, args, options);
  return dev ? Promise.resolve(dev()) : Promise.reject(new Error(`${command}: not in Tauri`))
}
