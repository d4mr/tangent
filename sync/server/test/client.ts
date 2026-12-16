// A client without encryption. The server can't tell the difference: it only sees random bytes.
import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import { setTimeout as pause } from "node:timers/promises";
import type { Answer, TestServer } from "./server.ts";

export const DAY = 86_400_000;
export const bytes = (length: number) => randomBytes(length).toString("base64url");
export const newPassword = () => ({ salt: bytes(16), memory: 65_536, passes: 3, lanes: 4, login: bytes(32), lock: bytes(60) });
export const newRecovery = () => ({ login: bytes(32), lock: bytes(60) });
export const newDevice = (name = "Ada's MacBook") => ({ id: bytes(16), token: bytes(32), name });
export const newEmail = () => (process.env.SYNC_EMAILS ?? "*@example.com").replace("*", randomBytes(8).toString("hex"));
export const record = (size = 156, more: object = {}) => ({ id: bytes(16), days: 0, sealed: bytes(size), ...more });

export type Password = ReturnType<typeof newPassword>;
export type Device = ReturnType<typeof newDevice>;

interface Letter { to: string; subject: string; text: string }

export class Client {
  server: TestServer;
  #codesRead = new Map<string, number>();
  constructor(server: TestServer) {
    this.server = server;
  }

  async send(method: string, path: string, body?: unknown, headers: Record<string, string> = {}): Promise<Answer> {
    const response = await fetch(this.server.url + path, {
      method, headers: { "content-type": "application/json", "sync-app": "Test/1.0.0", ...headers },
      ...(body !== undefined && { body: typeof body === "string" ? body : JSON.stringify(body) }),
    });
    assert.equal(response.headers.get("cache-control"), "no-store");
    return { status: response.status, body: await response.json(), headers: response.headers };
  }

  post = (path: string, body?: unknown, headers?: Record<string, string>) => this.send("POST", path, body, headers);

  /** The emails to an address. Waits until there are `enough`, if they're real. */
  async letters(to: string, enough: (letters: Letter[]) => boolean = () => true): Promise<Letter[]> {
    for (const end = Date.now() + (this.server.hasClock ? 0 : 120_000); ; await pause(1000)) {
      const letters: Letter[] = await this.server.hook("mail", { to });
      if (enough(letters) || Date.now() >= end) return letters;
    }
  }

  async sent(to: string, subject: string, text = ""): Promise<boolean> {
    const isIt = (letter: Letter) => letter.subject === subject && letter.text.includes(text);
    return (await this.letters(to, (letters) => letters.some(isIt))).some(isIt);
  }

  /** The last code. Waits for one that wasn't read yet, if the emails are real. */
  async lastCode(to: string): Promise<string> {
    const codes = (letters: Letter[]) => letters.flatMap(({ text }) => text.match(/^\d{6}\r?$/m) ?? []);
    const read = this.#codesRead.get(to) ?? 0;
    const all = codes(await this.letters(to, (letters) => codes(letters).length > read));
    assert.ok(all.length > 0, "no code was sent");
    this.#codesRead.set(to, all.length);
    return all.at(-1)!.trim();
  }

  async code(email: string, purpose: string, headers?: Record<string, string>): Promise<string> {
    ok(await this.post("/v1/codes", { email, for: purpose }, headers));
    return this.lastCode(email);
  }

  async signUp(email = newEmail()): Promise<Account> {
    const body = {
      email, code: await this.code(email, "sign-up"), account: bytes(16), password: newPassword(), recovery: newRecovery(),
      key_proof: bytes(32), device: newDevice(),
    };
    const { store } = ok(await this.post("/v1/accounts", body));
    return new Account(this, { ...body, id: body.account, store, keyProof: body.key_proof });
  }
}

/** What a switch to a new master key needs besides the stores. Only an established device can do it, so let a week pass first. */
export const newKey = (account: Account) => ({
  proofs: { password: account.password.login, recovery: account.recovery.login }, password: newPassword(), recovery: newRecovery(), key_proof: bytes(32),
  old_key_proof: account.keyProof, old_keys: [{ key: 1, sealed: bytes(60) }],
});

/** A code that can't be the right one. */
export const otherCode = (code: string) => String((Number(code) + 1) % 1_000_000).padStart(6, "0");

/** An account and what its owner knows about it. */
export class Account {
  client: Client;
  id: string;
  email: string;
  password: Password;
  recovery: ReturnType<typeof newRecovery>;
  keyProof: string;
  device: Device;
  store: string;

  constructor(client: Client, from: Omit<Account, "client" | "headers" | "as" | "signIn" | "addDevice" | "upload" | "download" | "overview" | "fail">) {
    this.client = client;
    this.id = from.id;
    this.email = from.email;
    this.password = from.password;
    this.recovery = from.recovery;
    this.keyProof = from.keyProof;
    this.device = from.device;
    this.store = from.store;
  }

  headers = (device = this.device) => ({ authorization: `Bearer ${this.id}.${device.id}.${device.token}` });
  as = (device: Device | undefined, method: string, path: string, body?: unknown) =>
    this.client.send(method, path, body, device ? this.headers(device) : {});

  signIn = (device: Device, proofs: object) => this.client.post("/v1/sign-in", { email: this.email, proofs, device });

  async addDevice(name = "Ada's phone"): Promise<Device> {
    const device = newDevice(name);
    ok(await this.signIn(device, { password: this.password.login, recovery: this.recovery.login }));
    return device;
  }

  upload = (after: number, records: object[], { device = this.device, store = this.store, key = 1 } = {}) =>
    this.as(device, "POST", "/v1/records", { store, key, after, records });

  download = (after = 0, { device = this.device, store }: { device?: Device; store?: string } = {}) =>
    this.as(device, "GET", `/v1/records?after=${after}${store ? `&store=${store}` : ""}`);

  overview = async (device = this.device) => ok(await this.as(device, "GET", "/v1/account"));
}

export async function openSocket(account: Account, device = account.device) {
  const url = `${account.client.server.url.replace("http", "ws")}/v1/socket`;
  const socket = new WebSocket(url, ["tangent-sync-1", `${account.id}.${device.id}.${device.token}`]);
  const messages: string[] = [];
  const closing = new Promise<number>((done) => socket.addEventListener("close", ({ code }) => done(code)));
  /** The close code. Miniflare takes 10 seconds to end a connection that the server closed. */
  const closed = () => Promise.race([closing, pause(15_000, "still open", { ref: false })]);
  socket.addEventListener("message", ({ data }) => void messages.push(data as string));
  await new Promise((done, fail) => {
    socket.addEventListener("open", done);
    socket.addEventListener("error", fail);
  });
  /** Waits for this many messages, or two seconds. */
  const received = async (count: number) => {
    for (let tries = 0; messages.length < count && tries < 200; tries++) await new Promise((done) => setTimeout(done, 10));
    return messages;
  };
  return { socket, closed, messages, received };
}

export function ok(answer: Answer): any {
  assert.equal(answer.status, 200, JSON.stringify(answer.body));
  return answer.body;
}

const STATUS: Record<string, number> = {
  bad_request: 400, signed_out: 401, wrong_proof: 403, code_needed: 403, must_wait: 403, update_needed: 403, behind: 409, store_changed: 409, taken: 409,
  too_large: 413, full: 413, undeliverable: 422, slow_down: 429,
};

export function fails(answer: Answer, error: string): any {
  assert.equal(answer.body.error, error, JSON.stringify(answer.body));
  assert.equal(answer.status, STATUS[error]);
  assert.equal(typeof answer.body.message, "string");
  if (error === "slow_down") {
    assert.ok(Number.isSafeInteger(answer.body.seconds) && answer.body.seconds > 0);
    assert.equal(answer.headers.get("retry-after"), String(answer.body.seconds));
  }
  return answer.body;
}
