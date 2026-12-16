// Answers, failures (section 7) and checks of everything that arrives.
import { MIB } from "./db.ts";
import type { Letter } from "./mail.ts";

export const MAX_BODY = MIB;
export const MAX_RECORD = 256 * 1024;

export interface Reply {
  status: number;
  body: Record<string, unknown>;
  /** An email the person is waiting for. It's sent before the answer. */
  letter?: Letter;
}

/** A failure from the table in section 7. What was stored before it is thrown, such as a counted attempt, stays stored. */
export class Refusal extends Error {
  reply: Reply;
  constructor(status: number, error: string, message: string, more: object = {}, extra: Partial<Reply> = {}) {
    super(error);
    this.reply = { status, body: { error, message, ...more }, ...extra };
  }
}

export const badRequest = (message: string, status = 400) => new Refusal(status, "bad_request", message);
export const signedOut = () => new Refusal(401, "signed_out", "Please sign in again.");
export const wrongProof = () => new Refusal(403, "wrong_proof", "Something you entered isn't right.");
export const codeNeeded = (letter: Letter) =>
  new Refusal(403, "code_needed", "We sent you a code by email.", {}, { letter });
export const mustWait = (until: number) =>
  new Refusal(403, "must_wait", "This isn't possible yet, to protect the account.", { until });
export const updateNeeded = () => new Refusal(403, "update_needed", "This version can't sync any more. Please update the app.");
export const behind = (last: number) => new Refusal(409, "behind", "Download first.", { last });
export const storeChanged = () => new Refusal(409, "store_changed", "Read everything again.");
export const taken = () => new Refusal(409, "taken", "This address can't be used.");
export const tooLarge = (message: string) => new Refusal(413, "too_large", message);
export const full = (message: string) => new Refusal(413, "full", message);
export const slowDown = (wait: number) => new Refusal(429, "slow_down", "Too many attempts. Try again later.", { seconds: wait });

/** Runs a call and turns a refusal into its answer. Anything else that's thrown is a bug and undoes the transaction. */
export function answer(work: () => object): Reply {
  try {
    return { status: 200, body: work() as Record<string, unknown> };
  } catch (error) {
    if (error instanceof Refusal) return error.reply;
    throw error;
  }
}

export interface NewPassword { salt: string; memory: number; passes: number; lanes: number; login: string; lock: string }
export interface NewRecovery { login: string; lock: string }
export interface Proofs { password?: string; recovery?: string; previous?: string; code?: string }
export interface Credential { id: string; token: string }
export interface NewDevice extends Credential { name: string }
export interface SyncRecord { id: string; days: number; format: number; sealed: string }
export interface OldKey { key: number; sealed: string }
export type Fields = Record<string, unknown>;

/** A master key sealed once: nonce, 32 bytes and tag. */
const SEALED_KEY = 12 + 32 + 16;
const ALPHABET = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/** The length in bytes of base64url without padding, or -1 if it isn't exactly how those bytes are written. */
export function bytesLength(text: string): number {
  const rest = text.length % 4;
  if (rest === 1 || !/^[A-Za-z0-9_-]*$/.test(text)) return -1;
  const unused = rest === 0 ? 0 : ALPHABET.indexOf(text[text.length - 1]!) & (rest === 2 ? 15 : 3);
  return unused === 0 ? Math.floor((text.length * 3) / 4) : -1;
}

export function fields(value: unknown, name: string): Fields {
  if (typeof value !== "object" || value === null || Array.isArray(value)) throw badRequest(`${name} must be an object.`);
  return value as Fields;
}

export function bytes(value: unknown, length: number, name: string): string {
  if (typeof value !== "string" || bytesLength(value) !== length) throw badRequest(`${name} must be ${length} bytes.`);
  return value;
}

export function whole(value: unknown, min: number, max: number, name: string): number {
  if (!Number.isSafeInteger(value) || (value as number) < min || (value as number) > max)
    throw badRequest(`${name} must be a whole number from ${min} to ${max}.`);
  return value as number;
}

export function email(value: unknown, name = "email"): string {
  if (typeof value !== "string" || value.length > 254 || !/^[^\s@<>"(),:;\\\[\]\p{C}]+@[^\s@<>"(),:;\\\[\]\p{C}]+$/u.test(value))
    throw badRequest(`${name} must be an email address.`);
  return value;
}

export function code(value: unknown, name = "code"): string {
  if (typeof value !== "string" || !/^[0-9]{6}$/.test(value)) throw badRequest(`${name} must be six digits.`);
  return value;
}

export function proofs(value: unknown): Proofs {
  const given = fields(value ?? {}, "proofs");
  const checked: Proofs = {};
  for (const name of ["password", "recovery", "previous"] as const)
    if (given[name] != null) checked[name] = bytes(given[name], 32, `proofs.${name}`);
  if (given.code != null) checked.code = code(given.code, "proofs.code");
  return checked;
}

export function newDevice(value: unknown): NewDevice {
  const { id, token, name } = fields(value, "device");
  if (typeof name !== "string" || name.length === 0 || name.length > 100 || /\p{C}/u.test(name))
    throw badRequest("device.name must be 1 to 100 characters.");
  return { id: bytes(id, 16, "device.id"), token: bytes(token, 32, "device.token"), name };
}

/** The only settings of Argon2id in version 1 (section 3.2), so that an answer with made-up ones looks like any other. */
export const SETTINGS = { memory: 65_536, passes: 3, lanes: 4 };

export function newPassword(value: unknown): NewPassword {
  const { salt, memory, passes, lanes, login, lock } = fields(value, "password");
  if (memory !== SETTINGS.memory || passes !== SETTINGS.passes || lanes !== SETTINGS.lanes)
    throw badRequest(`password must have ${JSON.stringify(SETTINGS)}.`);
  return {
    ...SETTINGS,
    salt: bytes(salt, 16, "password.salt"),
    login: bytes(login, 32, "password.login"),
    lock: bytes(lock, SEALED_KEY, "password.lock"),
  };
}

export function newRecovery(value: unknown): NewRecovery {
  const { login, lock } = fields(value, "recovery");
  return { login: bytes(login, 32, "recovery.login"), lock: bytes(lock, SEALED_KEY, "recovery.lock") };
}

export function oldKeys(value: unknown): OldKey[] {
  if (!Array.isArray(value) || value.length > 1000) throw badRequest("old_keys must be a list.");
  const list = value.map((entry) => {
    const { key, sealed } = fields(entry, "An old key");
    return { key: whole(key, 1, Number.MAX_SAFE_INTEGER, "old_keys.key"), sealed: bytes(sealed, SEALED_KEY, "old_keys.sealed") };
  });
  if (new Set(list.map(({ key }) => key)).size !== list.length) throw badRequest("old_keys names a key twice.");
  return list;
}

export function records(value: unknown): SyncRecord[] {
  if (!Array.isArray(value) || value.length === 0) throw badRequest("records must be a list with something in it.");
  const seen = new Set<string>();
  return value.map((entry) => {
    // New clients carry the format inside the ciphertext. Keep the v1
    // envelope readable by clients which still require its original field.
    const { id, days, format = 1, sealed } = fields(entry, "A record");
    const record = {
      id: bytes(id, 16, "id"),
      days: whole(days, 0, 65_535, "days"),
      format: whole(format, 1, Number.MAX_SAFE_INTEGER, "format"),
      sealed: typeof sealed === "string" ? sealed : "",
    };
    const length = bytesLength(record.sealed);
    if (length > MAX_RECORD) throw tooLarge("A record can have at most 256 KiB.");
    if (length < 12 + 16) throw badRequest("sealed must be a sealed record.");
    if (seen.has(record.id)) throw badRequest("An upload can have each record only once.");
    seen.add(record.id);
    return record;
  });
}
