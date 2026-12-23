// Every call into the Rust core goes through this file.
import { Channel, invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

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
  | { kind: "vpn"; id: number; reason: RouteReason };

export interface AddressPreview {
  address: HostAddress;
  route: Route;
}

/** A host as the person fills it in. Empty text means "not set". */
export interface Host {
  /** Missing until it is saved. */
  id: number | null;
  name: string;
  group: string;
  address: string;
  keyFile: string;
  jumpHosts: string;
  command: string;
  /** Seconds. 0 sends no signs of life. */
  keepAlive: number;
  way: Way;
}

/** How to reach a host. By default, its address decides. */
export type Way = { kind: "automatic" } | { kind: "direct" } | { kind: "vpn"; vpn: number };

export interface Size {
  columns: number;
  rows: number;
}

export type Status =
  | { kind: "connecting" }
  | { kind: "connected" }
  | { kind: "waiting"; seconds: number; problem: string }
  /** "early" means that the host did it before the person typed anything. */
  | { kind: "ended"; code: number | null; early: boolean }
  | { kind: "failed"; problem: string };

export interface HostKey {
  host: string;
  port: number;
  algorithm: string;
  fingerprint: string;
  /** Not empty means that the key has changed. */
  known: string[];
}

export interface Form {
  host: string;
  user: string | null;
  message: string | null;
  problem: string | null;
  fields: { label: string; hidden: boolean }[];
  /** Set when the answer can be remembered. */
  secret: object | null;
}

export type Question =
  | { kind: "hostKey"; question: number; key: HostKey }
  | { kind: "form"; question: number; form: Form; remembered: boolean }
  | { kind: "unanswered"; question: number; unanswered: { host: string; problem: string } };

/** Where a connection is on its way to the host. */
export type Step =
  | { kind: "tryDirectly"; vpn: number }
  | { kind: "waitForVpn"; vpn: number; triedDirectly: boolean }
  | { kind: "direct" }
  | { kind: "through"; vpn: number };

export type ShellEvent =
  | { kind: "status"; status: Status }
  | { kind: "step"; step: Step }
  | { kind: "notice"; text: string }
  | Question;

export interface Answer {
  values?: string[];
  remember?: boolean;
  /** Only for a host that does not answer. */
  way?: { kind: "vpn"; vpn: number } | { kind: "directlyAgain" };
}

export interface Folder {
  path: string;
  parent: string | null;
  entries: Entry[];
}

export interface Entry {
  name: string;
  /** A link counts as what it leads to. */
  kind: "folder" | "file" | "other";
  size: number;
  /** Seconds since 1970. */
  changed: number | null;
  rights: string | null;
}

export type Direction = "upload" | "download";

export interface Order {
  direction: Direction;
  fromFolder: string;
  name: string;
  toFolder: string;
}

export interface Transfer {
  id: number;
  direction: Direction;
  name: string;
  isFolder: boolean;
  files: number;
  size: number;
  sent: number;
  skipped: number;
  state: TransferState;
}

export type TransferState =
  | { kind: "waiting" }
  | { kind: "running"; resumed: boolean }
  | { kind: "checking" }
  | { kind: "paused" }
  | { kind: "retrying"; seconds: number; problem: string }
  | { kind: "exists"; name: string }
  | { kind: "done"; check: "same" | "size" | "changed" }
  | { kind: "skipped" }
  | { kind: "failed"; problem: string };

export type FilesEvent =
  | { kind: "transfer"; transfer: Transfer }
  | { kind: "transferGone"; id: number }
  | { kind: "step"; step: Step }
  | { kind: "notice"; text: string }
  | Question;

export type Protocol =
  | "anyConnect"
  | "globalProtect"
  | "fortinet"
  | "pulse"
  | "juniper"
  | "f5"
  | "array";

/** Networks such as 10.0.0.0/8, and names such as corp.example. */
export interface Scope {
  networks: string[];
  excluded: string[];
  domains: string[];
}

export interface Forward {
  port: number;
  host: string;
  hostPort: number;
}

/** A VPN as the person fills it in, and what the app has learned about it. */
export interface VpnProfile {
  /** Missing until it is saved. */
  id: number | null;
  name: string;
  gateway: string;
  protocol: Protocol;
  user: string;
  group: string;
  certificate: string;
  added: string[];
  learned: Scope;
  reconnect: boolean;
  stayActive: boolean;
  warn: boolean;
  atStart: boolean;
  socks: boolean;
  socksPort: number;
  forwards: Forward[];
}

/** What a VPN is doing now. All times are in seconds since 1970. */
export interface VpnReport {
  state: "off" | "signingIn" | "connected" | "reconnecting" | "needsSignIn";
  /** It signs in again while the old session still works. */
  renewing: boolean;
  problem: string | null;
  /** What the gateway did, when the last sign-in did not work. */
  steps: string[];
  session: { since: number; until: number | null; addresses: string[] } | null;
  log: VpnLogEntry[];
}

export type VpnLogEntry = { time: number } & (
  | { kind: "signedIn" }
  | { kind: "back"; cause: "sleep" | "network" | "unknown"; seconds: number; streams: number }
  | { kind: "ended"; problem: string }
  | { kind: "disconnected" }
);

export type VpnQuestion =
  | {
      kind: "certificate";
      question: number;
      host: string;
      fingerprint: string;
      problem: string;
      hasChanged: boolean;
    }
  | {
      kind: "signIn";
      question: number;
      message: string | null;
      problem: string | null;
      /** What the gateway did until the problem came. */
      steps: string[];
      /** The group that the person has picked before. Only with a problem. */
      group: string | null;
      fields: VpnField[];
      /** False for a code that works only once. */
      canRemember: boolean;
      remembered: boolean;
    }
  /** The person signs in on a web page. An answer opens it once more. */
  | {
      kind: "web";
      question: number;
      host: string;
      /** The page is in a window of the app, and not in the browser. */
      inWindow: boolean;
      problem: string | null;
    };

export interface VpnField {
  label: string;
  hidden: boolean;
  /** Not empty means that the person picks one of these. */
  choices: { name: string; label: string }[];
  value: string;
}

export type VpnEvent =
  | {
      kind: "vpn";
      vpn: number;
      report: VpnReport;
      question: VpnQuestion | null;
      ports: { port: number; problem: string | null }[];
    }
  /** The app has learned something, so the list is out of date. */
  | { kind: "changed" };

// All of these reject with a sentence that can be shown as it is.

export function previewAddress(input: string): Promise<AddressPreview> {
  return invoke("preview_address", { input });
}

export function listHosts(): Promise<Host[]> {
  return invoke("list_hosts");
}

/** The hosts that are behind a VPN, with the number of the VPN. */
export function hostsBehindVpns(): Promise<[host: number, vpn: number][]> {
  return invoke("hosts_behind_vpns");
}

export function saveHost(host: Host): Promise<Host> {
  return invoke("save_host", { host });
}

export function deleteHost(id: number): Promise<void> {
  return invoke("delete_host", { id });
}

/**
 * Without a host, the shell runs on this computer. `receive` gets bytes for the
 * terminal, and everything else as an event.
 */
export function openShell(
  host: Host | null,
  size: Size,
  receive: (message: ArrayBuffer | ShellEvent) => void,
): Promise<number> {
  return invoke("open_shell", { host, size, events: new Channel(receive) });
}

export function closeShell(shell: number): Promise<void> {
  return invoke("close_shell", { shell });
}

/** Wait for it before the next call, or the text can get out of order. */
export function writeShell(shell: number, data: Uint8Array): Promise<void> {
  return invoke("write_shell", { shell, data });
}

export function resizeShell(shell: number, size: Size): Promise<void> {
  return invoke("resize_shell", { shell, size });
}

export function reconnectShell(shell: number): Promise<void> {
  return invoke("reconnect_shell", { shell });
}

export function shellWasShown(shell: number, bytes: number): Promise<void> {
  return invoke("shell_was_shown", { shell, bytes });
}

export function answerShell(
  shell: number,
  question: number,
  answer: Answer | null,
): Promise<void> {
  return invoke("answer_shell", { shell, question, answer });
}

export function openFiles(host: Host, receive: (event: FilesEvent) => void): Promise<number> {
  return invoke("open_files", { host, events: new Channel(receive) });
}

/** Stops its transfers. The same transfer goes on from there another time. */
export function closeFiles(files: number): Promise<void> {
  return invoke("close_files", { files });
}

export function answerFiles(
  files: number,
  question: number,
  answer: Answer | null,
): Promise<void> {
  return invoke("answer_files", { files, question, answer });
}

/** An empty path is the home folder. */
export function listRemote(files: number, path: string): Promise<Folder> {
  return invoke("list_remote", { files, path });
}

export function createRemoteFolder(files: number, folder: string, name: string): Promise<void> {
  return invoke("create_remote_folder", { files, folder, name });
}

export function listLocal(path: string): Promise<Folder> {
  return invoke("list_local", { path });
}

export function createLocalFolder(folder: string, name: string): Promise<void> {
  return invoke("create_local_folder", { folder, name });
}

export function addTransfers(files: number, orders: Order[]): Promise<void> {
  return invoke("add_transfers", { files, orders });
}

export function pauseTransfers(files: number, paused: boolean): Promise<void> {
  return invoke("pause_transfers", { files, paused });
}

export function answerTransfer(
  files: number,
  transfer: number,
  conflict: "replace" | "skip",
): Promise<void> {
  return invoke("answer_transfer", { files, transfer, conflict });
}

export function retryTransfer(files: number, transfer: number): Promise<void> {
  return invoke("retry_transfer", { files, transfer });
}

export function cancelTransfer(files: number, transfer: number): Promise<void> {
  return invoke("cancel_transfer", { files, transfer });
}

export function clearTransfers(files: number): Promise<void> {
  return invoke("clear_transfers", { files });
}

export function listVpns(): Promise<VpnProfile[]> {
  return invoke("list_vpns");
}

export function saveVpn(vpn: VpnProfile): Promise<VpnProfile> {
  return invoke("save_vpn", { vpn });
}

export function deleteVpn(id: number): Promise<void> {
  return invoke("delete_vpn", { id });
}

/** Tells about every VPN at once, and then about every change. */
export function watchVpns(receive: (event: VpnEvent) => void): Promise<void> {
  return invoke("watch_vpns", { events: new Channel(receive) });
}

/** `again` signs in although the VPN is on. The old session works until then. */
export function connectVpn(id: number, again = false): Promise<void> {
  return invoke("connect_vpn", { id, again });
}

/** Also stops a sign-in. */
export function disconnectVpn(id: number): Promise<void> {
  return invoke("disconnect_vpn", { id });
}

export function answerVpn(id: number, question: number, answer: Answer | null): Promise<void> {
  return invoke("answer_vpn", { id, question, answer });
}

export type Theme = "system" | "light" | "dark";

export interface Settings {
  theme: Theme;
  /** The size of the text in the terminals, in pixels. */
  textSize: number;
  /** Lines that a terminal keeps above its screen. */
  keptLines: number;
  /** Look for a newer HarborTerm at every start. */
  lookForUpdates: boolean;
}

export function loadSettings(): Promise<Settings> {
  return invoke("settings");
}

/** Returns them as they are now, because some numbers have limits. */
export function saveSettings(settings: Settings): Promise<Settings> {
  return invoke("save_settings", { settings });
}

export interface About {
  version: string;
  website: string;
  /** Apps that somebody has built on their own get no updates. */
  canUpdate: boolean;
}

export function about(): Promise<About> {
  return invoke("about");
}

/** Opens it in the browser of the person. */
export function openWebsite(): Promise<void> {
  return invoke("open_website");
}

export interface NewVersion {
  version: string;
  notes: string;
}

export function lookForUpdate(): Promise<NewVersion | null> {
  return invoke("look_for_update");
}

/** Starts the app again. `receive` gets numbers from 0 to 1 until then. */
export function installUpdate(receive: (done: number) => void): Promise<void> {
  const progress = new Channel<number>(receive);
  return invoke("install_update", { progress });
}

/** Only a Mac has this menu. `receive` gets the name of an action. */
export async function watchMenu(receive: (action: string) => void): Promise<void> {
  if (inApp) await listen<string>("menu", ({ payload }) => receive(payload));
}
