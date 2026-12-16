// The calls of section 7: checks what arrives, finds the account, and passes it on.
import { bearer, credential, maybeBearer, network, readBody, respond, socketCredential } from "./http.ts";
import type { Env } from "./object.ts";
import { report } from "./report.ts";
import { Secrets } from "./secrets.ts";
import { appOf, checkVersion } from "./versions.ts";
import {
  Refusal, badRequest, bytes, bytesLength, code, email, newDevice, newPassword, newRecovery, oldKeys, proofs, records, slowDown, taken, whole,
  wrongProof, type Fields, type Reply,
} from "./wire.ts";

export { AccountObject } from "./account-object.ts";
export { AddressObject } from "./address-object.ts";
export { Restore } from "./restore.ts";

interface Call { env: Env; request: Request; url: URL; body: Fields }
type Handler = (call: Call) => Promise<Reply>;

/** What a stopped version can't do any more. Its person can still sign in, sign devices out and erase the account. */
const SYNCING = ["GET /v1/records", "POST /v1/records", "POST /v1/stores", "POST /v1/stores/switch"];
const NETWORK_WAIT = 60;
const UNAVAILABLE: Reply = { status: 503, body: { error: "unavailable", message: "Something went wrong. Try again later." } };
const MAX_NUMBER = Number.MAX_SAFE_INTEGER;

const accountObject = (env: Env, id: string) => env.ACCOUNTS.get(env.ACCOUNTS.idFromName(id));
const addressObject = (env: Env, address: string) =>
  env.ADDRESSES.get(env.ADDRESSES.idFromName(Secrets.of(env).addressName(address)));

/** Seconds that this network has to wait, or 0. */
async function networkWait({ env, request }: Call): Promise<number> {
  const { success } = await env.NETWORK_LIMIT.limit({ key: network(request.headers.get("cf-connecting-ip") ?? "") });
  return success ? 0 : NETWORK_WAIT;
}

async function checkNetwork(call: Call): Promise<void> {
  const wait = await networkWait(call);
  if (wait > 0) throw slowDown(wait);
}

/**
 * The object to ask about an address. Without an account it's one that doesn't exist, so that the rest of the call is the same. A wait is passed on and
 * not answered here, because it doesn't apply to known devices.
 */
async function strangersAccount(call: Call, address: string) {
  const blocked = await networkWait(call);
  const { account, wait } = await addressObject(call.env, address).look(blocked === 0);
  return { object: accountObject(call.env, account ?? Secrets.of(call.env).nobody(address)), wait: Math.max(wait, blocked) };
}

/** Who makes a call that works with a signed-in device, or with an address and an emailed code. */
async function caller(call: Call) {
  if (call.request.headers.has("authorization")) {
    const { account, who } = bearer(call.request);
    return { object: accountObject(call.env, account), caller: { who } };
  }
  const address = email(call.body.email);
  const { object, wait } = await strangersAccount(call, address);
  return { object, caller: { email: address, wait } };
}

/** Repeats a call that claims an address for as long as another account only seems to have it. */
async function claiming(env: Env, address: string, attempt: () => Promise<Reply | { held: string }>): Promise<Reply> {
  for (let tries = 0; tries < 3; tries++) {
    const result = await attempt();
    if (!("held" in result)) return result;
    if (!(await accountObject(env, result.held).letGo(result.held, address))) throw taken();
  }
  throw slowDown(1);
}

/** The distance to an object, or whether it was in memory, could show if an address has an account. So these answers all take the same time. */
const evenly = (handler: Handler): Handler => async (call) => {
  const wait = new Promise((done) => setTimeout(done, call.env.EVEN_ANSWER_MS));
  try {
    return await handler(call);
  } finally {
    await wait;
  }
};

/** The same for calls that also work with a signed-in device, which has nothing to find out. */
const evenlyForStrangers = (handler: Handler): Handler => (call) =>
  (call.request.headers.has("authorization") ? handler : evenly(handler))(call);

const signedIn = (call: Call) => {
  const { account, who } = bearer(call.request);
  return { id: account, object: accountObject(call.env, account), who };
};

const calls: Record<string, Handler> = {
  "POST /v1/codes": evenly(async (call) => {
    const address = email(call.body.email);
    const purpose = call.body.for;
    if (purpose !== "sign-up" && purpose !== "new-address" && purpose !== "recover" && purpose !== "account")
      throw badRequest("for must be sign-up, recover, account or new-address.");
    if (purpose === "recover" || purpose === "account") {
      const device = maybeBearer(call.request);
      const reply = device && (await accountObject(call.env, device.account).codeForDevice({ who: device.who, email: address, purpose }));
      if (reply) return reply;
    }
    await checkNetwork(call);
    if (purpose === "sign-up" || purpose === "new-address") return addressObject(call.env, address).sendCode(address, purpose);
    const { account, wait } = await addressObject(call.env, address).lookForCode();
    if (wait > 0) throw slowDown(wait);
    return accountObject(call.env, account ?? Secrets.of(call.env).nobody(address)).code({ email: address, purpose });
  }),

  "POST /v1/accounts": evenly(async (call) => {
    const { env, body } = call;
    const input = {
      account: bytes(body.account, 16, "account"), email: email(body.email), code: code(body.code), password: newPassword(body.password),
      recovery: newRecovery(body.recovery), keyProof: bytes(body.key_proof, 32, "key_proof"), device: newDevice(body.device),
    };
    await checkNetwork(call);
    return claiming(env, input.email, () => accountObject(env, input.account).create(input));
  }),

  "POST /v1/salts": evenly(async (call) => {
    const address = email(call.body.email);
    await checkNetwork(call);
    const { account } = await addressObject(call.env, address).look(false);
    return accountObject(call.env, account ?? Secrets.of(call.env).nobody(address)).read("salts", { email: address });
  }),

  "POST /v1/sign-in": evenly(async (call) => {
    const input = { email: email(call.body.email), proofs: proofs(call.body.proofs), device: newDevice(call.body.device) };
    const { object, wait } = await strangersAccount(call, input.email);
    return object.change("signIn", { ...input, wait });
  }),

  "POST /v1/recover": evenly(async (call) => {
    const input = { email: email(call.body.email), proofs: proofs(call.body.proofs), device: newDevice(call.body.device) };
    const { object, wait } = await strangersAccount(call, input.email);
    return object.change("recover", { ...input, wait });
  }),

  "POST /v1/recover/finish": async ({ env, body }) => {
    const input = { password: newPassword(body.password), keyProof: bytes(body.key_proof, 32, "key_proof") };
    const [account = "", secret = "", more] = typeof body.ticket === "string" ? body.ticket.split(".") : [];
    if (bytesLength(account) !== 16 || bytesLength(secret) !== 32 || more !== undefined) throw wrongProof();
    return accountObject(env, account).change("finishRecovery", { ...input, secret });
  },

  "GET /v1/account": async (call) => {
    const { object, who } = signedIn(call);
    return object.read("overview", { who });
  },

  "POST /v1/account/password": async (call) => {
    const { object, who } = signedIn(call);
    const { body } = call;
    const signOutOthers = body.sign_out_others ?? false;
    if (typeof signOutOthers !== "boolean") throw badRequest("sign_out_others must be true or false.");
    return object.change("changePassword", {
      who, proofs: proofs(body.proofs), password: newPassword(body.password), keyProof: bytes(body.key_proof, 32, "key_proof"), signOutOthers,
    });
  },

  "POST /v1/account/recovery-key": async (call) => {
    const { object, who } = signedIn(call);
    const { body } = call;
    return object.change("replaceRecoveryKey", {
      who, proofs: proofs(body.proofs), recovery: newRecovery(body.recovery), keyProof: bytes(body.key_proof, 32, "key_proof"),
    });
  },

  "POST /v1/account/email": async (call) => {
    const { id, object, who } = signedIn(call);
    const input = { who, proofs: proofs(call.body.proofs), email: email(call.body.email) };
    const newCode = code(call.body.new_code, "new_code");
    return claiming(call.env, input.email, () => object.changeEmail(id, newCode, input));
  },

  "POST /v1/account/keep": async (call) => {
    const { object, who } = signedIn(call);
    return object.change("keep", { who });
  },

  "POST /v1/account/erase": evenlyForStrangers(async (call) => {
    const given = proofs(call.body.proofs);
    const { object, caller: by } = await caller(call);
    return object.change("erase", { caller: by, proofs: given });
  }),

  "POST /v1/devices/sign-out": evenlyForStrangers(async (call) => {
    const { devices } = call.body;
    if (devices !== "others" && devices !== "all" && !Array.isArray(devices)) throw badRequest('devices must be a list, "others" or "all".');
    const chosen = Array.isArray(devices) ? devices.map((id) => bytes(id, 16, "devices")) : devices;
    const given = proofs(call.body.proofs);
    const { object, caller: by } = await caller(call);
    return object.change("signOut", { caller: by, proofs: given, devices: chosen });
  }),

  "GET /v1/records": async (call) => {
    const { object, who } = signedIn(call);
    const store = call.url.searchParams.get("store");
    const after = call.url.searchParams.get("after") ?? "0";
    return object.read("download", {
      who,
      store: store === null ? null : bytes(store, 16, "store"),
      after: whole(/^\d+$/.test(after) ? Number(after) : NaN, 0, MAX_NUMBER, "after"),
    });
  },

  "POST /v1/records": async (call) => {
    const { object, who } = signedIn(call);
    const { body } = call;
    return object.upload({
      who, store: bytes(body.store, 16, "store"), key: whole(body.key, 1, MAX_NUMBER, "key"), after: whole(body.after, 0, MAX_NUMBER, "after"),
      records: records(body.records),
    });
  },

  "POST /v1/stores": async (call) => {
    const { object, who } = signedIn(call);
    return object.change("makeStore", { who, key: whole(call.body.key, 1, MAX_NUMBER, "key") });
  },

  "POST /v1/stores/switch": async (call) => {
    const { object, who } = signedIn(call);
    const { body } = call;
    const newKey = body.password == null ? null : {
      proofs: proofs(body.proofs), password: newPassword(body.password), recovery: newRecovery(body.recovery),
      keyProof: bytes(body.key_proof, 32, "key_proof"), oldKeys: oldKeys(body.old_keys),
      oldKeyProof: body.old_key_proof == null ? null : bytes(body.old_key_proof, 32, "old_key_proof"),
    };
    return object.change("switchStore", {
      who, newKey, from: bytes(body.from, 16, "from"), to: bytes(body.to, 16, "to"), after: whole(body.after, 0, MAX_NUMBER, "after"),
      last: whole(body.last, 0, MAX_NUMBER, "last"),
    });
  },
};

export default {
  async fetch(request, env) {
    if (env.CLOSED) return respond(UNAVAILABLE);
    const url = new URL(request.url);
    const name = `${request.method} ${url.pathname}`;
    try {
      if (name === "GET /v1/socket") {
        const { account } = credential(socketCredential(request));
        return await accountObject(env, account).fetch(request);
      }
      const handler = calls[name];
      if (!handler) throw badRequest("There is no such call.", 404);
      const app = appOf(request);
      if (SYNCING.includes(name)) checkVersion(app, env.STOPPED_VERSIONS);
      const body = request.method === "POST" ? await readBody(request) : {};
      return respond(await handler({ env, request, url, body }));
    } catch (error) {
      if (error instanceof Refusal) return respond(error.reply);
      report(calls[name] ? name : "a call", error);
      return respond(UNAVAILABLE);
    }
  },
} satisfies ExportedHandler<Env>;
