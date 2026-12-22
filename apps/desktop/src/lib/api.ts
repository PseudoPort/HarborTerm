// Every call into the Rust core goes through this file.
import { Channel, invoke, isTauri } from "@tauri-apps/api/core";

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
}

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
  | { kind: "form"; question: number; form: Form; remembered: boolean };

export type ShellEvent =
  | { kind: "status"; status: Status }
  | { kind: "notice"; text: string }
  | Question;

export interface Answer {
  values: string[];
  remember: boolean;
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
  | { kind: "notice"; text: string }
  | Question;

// All of these reject with a sentence that can be shown as it is.

export function previewAddress(input: string): Promise<AddressPreview> {
  return invoke("preview_address", { input });
}

export function listHosts(): Promise<Host[]> {
  return invoke("list_hosts");
}

export function saveHost(host: Host): Promise<Host> {
  return invoke("save_host", { host });
}

export function deleteHost(id: number): Promise<void> {
  return invoke("delete_host", { id });
}

/** `receive` gets bytes for the terminal, and everything else as an event. */
export function openShell(
  host: Host,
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
