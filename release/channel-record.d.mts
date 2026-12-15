export type Channel = "nightly" | "stable";
export type Arch = "arm64";

export interface Release {
  channel: Channel;
  arch: Arch;
  bundle_id: string;
  display_version: string;
  build: number;
  minimum_os: string;
  created_at: string;
  source: { tangent: string; secant: string; chromium: string };
  artifact: { url: string; length: number; sha256: string; ed_signature: string };
}

export interface ChannelRecord {
  schema_version: 1;
  channel: Channel;
  arch: Arch;
  revision: number;
  updated_at: string;
  state: "empty" | "active" | "halted";
  highest_issued_build: number;
  feed: { key: string; sha256: string; length: number };
  release?: Release;
  halt?: { build: number; reason: string };
}

export const CHANNELS: Readonly<Record<Channel, { bundleId: string; dmgName: string }>>;
export const ARCHES: readonly Arch[];
export const MINIMUM_MACOS_MAJOR: number;
export const DOWNLOAD_ORIGIN: string;
export const UPDATES_ORIGIN: string;
export function isChannel(value: unknown): value is Channel;
export function isArch(value: unknown): value is Arch;
export function recordKey(channel: string, arch: string): string;
export function feedKey(channel: string, arch: string, sha256: string): string;
export function historyKey(channel: string, arch: string, revision: number, sha256: string): string;
export function artifactKey(channel: Channel, build: number, arch: string): string;
export function artifactUrl(channel: Channel, build: number, arch: string): string;
export function appcastUrl(channel: string, arch: string): string;
export function releaseJsonUrl(channel: string, arch: string): string;
export function sha256Hex(bytes: ArrayBuffer | Uint8Array): Promise<string>;
export function validateSchema(value: unknown, schema: unknown, root?: unknown, path?: string): string[];
export function validateChannelRecord(record: unknown, schema: unknown): string[];
export function checkAppcast(bytes: Uint8Array, record: ChannelRecord): string[];
export function createAppcast(channel: Channel, release?: Release, notes?: string): string;
