// Every call into the Rust core goes through this file.
import { invoke, isTauri } from "@tauri-apps/api/core";

/** False when somebody opens the page of the dev server in a browser. */
export const inApp = isTauri();

export interface Hop {
  user: string | null;
  host: string;
  port: number;
}

export interface HostAddress extends Hop {
  identityFile: string | null;
  jumpHosts: Hop[];
}

export type RouteReason =
  | { kind: "network"; value: string }
  | { kind: "domain"; value: string };

export type Route =
  | { kind: "direct" }
  | { kind: "vpn"; name: string; reason: RouteReason };

export interface AddressPreview {
  address: HostAddress;
  route: Route;
}

/** Rejects with a sentence that can be shown as it is. */
export function previewAddress(input: string): Promise<AddressPreview> {
  return invoke("preview_address", { input });
}
