import type { Artifact, ChannelRecord, Release } from "./channel-record.mjs";

export interface StoredObject { bytes: Uint8Array; etag: string }
export interface ObjectMeta { contentType: string; cacheControl: string }
export interface ObjectStore {
  get(key: string): Promise<StoredObject | null>;
  putIfAbsent(key: string, bytes: Uint8Array, meta: ObjectMeta): Promise<{ created: boolean }>;
  putIfMatch(key: string, bytes: Uint8Array, etag: string, meta: ObjectMeta): Promise<{ ok: boolean }>;
}
type FetchLike = (url: string, init?: RequestInit) => Promise<Response>;
interface Common {
  control: ObjectStore;
  channel: string;
  arch: string;
  feedBytes: Uint8Array;
  edPublicKey: string;
  fetchImpl?: FetchLike;
  now?: () => Date;
}

export const RECORD_SCHEMA: unknown;
export class PublishError extends Error {}
export function readRecord(control: ObjectStore, channel: string, arch: string):
  Promise<{ record: ChannelRecord; etag: string; bytes: Uint8Array } | null>;
export function verifyEd25519(bytes: Uint8Array, signatureB64: string, publicKeyB64: string): Promise<boolean>;
export function verifyArtifactBytes(bytes: Uint8Array, artifact: Artifact, publicKeyB64: string, where: string): Promise<void>;
export function bootstrapChannel(args: Common & { highestIssuedBuild: number; confirmEmptyHistory: boolean }): Promise<ChannelRecord>;
export function publishRelease(args: Common & {
  downloads: ObjectStore; release: Release; dmgBytes: Uint8Array; edPublicKey: string;
  /** The bytes of each delta the release names, by the build it starts from. */
  deltaBytes?: Map<number, Uint8Array>;
}): Promise<ChannelRecord>;
export function haltChannel(args: Common & {
  reason: string; fallback?: Release;
}): Promise<ChannelRecord>;
export function r2Store(args: {
  accountId: string; bucket: string; accessKeyId: string; secretAccessKey: string;
  fetchImpl?: FetchLike; now?: () => Date;
}): ObjectStore;
