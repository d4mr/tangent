// Only people that Cloudflare Access let in. Access puts a signed token on each request, and this checks it again, so that nothing is open if Access is
// off, set up for another address, or gone around.
import { Refusal } from "../wire.ts";

/** Both are secrets of the Worker, so that they aren't in the repository. Without either, nobody gets in. */
export interface AccessEnv {
  /** Such as `example.cloudflareaccess.com`. */
  ACCESS_TEAM_DOMAIN?: string;
  /** The "Application Audience (AUD) Tag" of the application in Access. */
  ACCESS_AUD?: string;
}
/** Throws unless the request may go on. */
export type Check = (request: Request, env: AccessEnv) => Promise<void>;

const KEYS_LAST = 10 * 60_000;
/** Access changes its keys now and then. An unknown one is looked up at once, but not more often than this. */
const LOOK_AGAIN = 60_000;
/** Seconds that two clocks can differ. */
const LEEWAY = 30;
const RS256 = { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" };

let known: { team: string; at: number; keys: Map<string, CryptoKey> } | null = null;

const missing = () => new Refusal(401, "signed_out", "Sign in with Cloudflare Access first.");
const denied = () => new Refusal(403, "denied", "Cloudflare Access didn't let this request in.");

async function fetchKeys(team: string): Promise<Map<string, CryptoKey>> {
  const response = await fetch(`https://${team}/cdn-cgi/access/certs`, { redirect: "manual" });
  if (!response.ok) throw new Error("the keys of Access can't be read");
  const { keys } = await response.json() as { keys: (JsonWebKey & { kid: string })[] };
  const imported = keys
    .filter(({ kty }) => kty === "RSA")
    .map(async (key) => [key.kid, await crypto.subtle.importKey("jwk", key, RS256, false, ["verify"])] as const);
  return new Map(await Promise.all(imported));
}

async function keyOf(team: string, kid: string, now: number): Promise<CryptoKey | undefined> {
  const age = known?.team === team ? Math.abs(now - known.at) : Infinity;
  if (age >= KEYS_LAST || (age >= LOOK_AGAIN && !known!.keys.has(kid))) known = { team, at: now, keys: await fetchKeys(team) };
  return known!.keys.get(kid);
}

const object = (part: string): Record<string, unknown> => Object(JSON.parse(Buffer.from(part, "base64url").toString("utf8")));

/** Whether Access made this token for this application, and it's valid now. Anything unexpected throws, which counts as no. */
async function valid(token: string, team: string, audience: string, now: number): Promise<boolean> {
  const [head = "", body = "", signature = "", more] = token.split(".");
  if (more !== undefined) return false;
  const { alg, kid } = object(head);
  if (alg !== "RS256" || typeof kid !== "string") return false;
  const key = await keyOf(team, kid, now);
  if (!key || !(await crypto.subtle.verify(RS256, key, Buffer.from(signature, "base64url"), Buffer.from(`${head}.${body}`)))) return false;
  const { iss, aud, exp, nbf = 0 } = object(body);
  const time = now / 1000;
  return iss === `https://${team}` && (Array.isArray(aud) ? aud : [aud]).includes(audience)
    && typeof exp === "number" && exp > time - LEEWAY && typeof nbf === "number" && nbf <= time + LEEWAY;
}

export async function checkAccess(request: Request, { ACCESS_TEAM_DOMAIN: team, ACCESS_AUD: audience }: AccessEnv, now = Date.now()): Promise<void> {
  if (!team || !audience || !/^[a-z0-9-]+\.cloudflareaccess\.com$/.test(team))
    throw new Error("ACCESS_TEAM_DOMAIN or ACCESS_AUD isn't set, or isn't what it should be");
  const token = request.headers.get("cf-access-jwt-assertion");
  if (!token) throw missing();
  // A token that can't be read throws too, and that isn't worth a line in the log. Keys that can't be fetched are.
  if (!(await valid(token, team, audience, now).catch((error: unknown) => {
    if (error instanceof SyntaxError) return false;
    throw error;
  }))) throw denied();
}

/** `check`, with everything that goes wrong in it counting as no. */
export const closed = (check: Check, report: (error: unknown) => void): Check => async (request, env) => {
  try {
    await check(request, env);
  } catch (error) {
    if (error instanceof Refusal) throw error;
    report(error);
    throw denied();
  }
};
