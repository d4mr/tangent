// Everything that depends on SERVER_SECRET, which is never in the database (section 9.1).
import { createCipheriv, createDecipheriv, createHmac, createHash, hkdfSync, randomBytes, timingSafeEqual } from "node:crypto";
import { SETTINGS } from "./wire.ts";

type Label = "addresses" | "backups" | "check" | "codes" | "locks" | "logins" | "nobody" | "salts";

export const randomId = () => randomBytes(16).toString("base64url");
export const randomToken = () => randomBytes(32).toString("base64url");

/** Enough for random tokens, which can't be guessed. Everything else goes through `Secrets.mac`. */
export const sha256 = (value: string) => createHash("sha256").update(Buffer.from(value, "base64url")).digest("base64url");

export function same(a: string, b: string): boolean {
  const [x, y] = [Buffer.from(a), Buffer.from(b)];
  return x.length === y.length && timingSafeEqual(x, y);
}

export class Secrets {
  #secret: string;
  #keys = new Map<Label, Buffer>();

  constructor(secret: string | undefined) {
    if (!secret || secret.length < 32) throw new Error("SERVER_SECRET must have at least 32 characters");
    this.#secret = secret;
  }

  /**
   * With another secret every account would seem not to exist, and people would sign up again. So the configuration says which secret it must be, and with
   * any other one nothing works.
   */
  static of(env: { SERVER_SECRET: string | undefined; SECRET_CHECK: string }): Secrets {
    const secrets = new Secrets(env.SERVER_SECRET);
    if (!same(secrets.check(), env.SECRET_CHECK)) throw new Error("SERVER_SECRET isn't the one that SECRET_CHECK belongs to");
    return secrets;
  }

  /** Shows which secret this is without giving it away. */
  check = () => this.mac("check").slice(0, 16);

  #key(label: Label): Buffer {
    const known = this.#keys.get(label);
    if (known) return known;
    const key = Buffer.from(hkdfSync("sha256", this.#secret, "", `tangent-sync-server/1/${label}`, 32));
    this.#keys.set(label, key);
    return key;
  }

  mac(label: Label, ...parts: string[]): string {
    return createHmac("sha256", this.#key(label)).update(JSON.stringify(parts)).digest("base64url");
  }

  lock(value: string, ...context: string[]): string {
    const nonce = randomBytes(12);
    const cipher = createCipheriv("aes-256-gcm", this.#key("locks"), nonce).setAAD(Buffer.from(JSON.stringify(context)));
    return Buffer.concat([nonce, cipher.update(value, "utf8"), cipher.final(), cipher.getAuthTag()]).toString("base64url");
  }

  unlock(locked: string, ...context: string[]): string {
    const bytes = Buffer.from(locked, "base64url");
    const cipher = createDecipheriv("aes-256-gcm", this.#key("locks"), bytes.subarray(0, 12));
    cipher.setAAD(Buffer.from(JSON.stringify(context))).setAuthTag(bytes.subarray(-16));
    return cipher.update(bytes.subarray(12, -16), undefined, "utf8") + cipher.final("utf8");
  }

  /** The name of an address object. Upper and lower case are the same address. */
  addressName = (email: string) => this.mac("addresses", email.toLowerCase());

  /** Where to look for the account of an address that has none, so that looking takes as long. */
  nobody = (email: string) => this.#short("nobody", email);

  /** What `POST /v1/salts` answers if there is no such password. */
  madeUpSalt = (email: string, which: "current" | "previous") => ({
    salt: this.#short("salts", email, which),
    ...SETTINGS,
  });

  #short(label: Label, email: string, ...more: string[]): string {
    return Buffer.from(this.mac(label, email.toLowerCase(), ...more), "base64url").subarray(0, 16).toString("base64url");
  }
}
