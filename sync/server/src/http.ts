import { MAX_BODY, badRequest, bytesLength, signedOut, tooLarge, type Credential, type Fields, type Reply } from "./wire.ts";

export const PROTOCOL = "tangent-sync-1";

export function respond({ status, body }: Reply): Response {
  const headers = new Headers({ "cache-control": "no-store" });
  if (status === 429) headers.set("retry-after", String(body.seconds));
  return Response.json(body, { status, headers });
}

/** `<account ID>.<device ID>.<token>` */
export function credential(text: string): { account: string; who: Credential } {
  const parts = text.split(".");
  const [account = "", id = "", token = ""] = parts;
  if (parts.length !== 3 || bytesLength(account) !== 16 || bytesLength(id) !== 16 || bytesLength(token) !== 32) throw signedOut();
  return { account, who: { id, token } };
}

export const bearer = (request: Request) => credential(/^Bearer (\S+)$/i.exec(request.headers.get("authorization") ?? "")?.[1] ?? "");

/** For a call that also works without a credential. One that can't be right counts as none. */
export function maybeBearer(request: Request): ReturnType<typeof bearer> | null {
  try {
    return bearer(request);
  } catch {
    return null;
  }
}

/** The credential is the second of the two subprotocols. */
export function socketCredential(request: Request): string {
  const [protocol, text = ""] = (request.headers.get("sec-websocket-protocol") ?? "").split(",").map((part) => part.trim());
  if (request.headers.get("upgrade")?.toLowerCase() !== "websocket" || protocol !== PROTOCOL)
    throw badRequest(`This call opens a WebSocket with the subprotocol ${PROTOCOL}.`, 426);
  return text;
}

/** Reads a JSON object of at most 1 MiB, and no further than that. No body counts as an empty object. */
export async function readBody(request: Request): Promise<Fields> {
  const chunks: Uint8Array[] = [];
  let length = 0;
  if (Number(request.headers.get("content-length")) > MAX_BODY) throw tooLarge("A body can have at most 1 MiB.");
  for await (const chunk of request.body ?? []) {
    length += chunk.length;
    if (length > MAX_BODY) throw tooLarge("A body can have at most 1 MiB.");
    chunks.push(chunk);
  }
  if (length === 0) return {};
  let value: unknown;
  try {
    value = JSON.parse(new TextDecoder("utf-8", { fatal: true, ignoreBOM: false }).decode(Buffer.concat(chunks)));
  } catch {
    throw badRequest("The body isn't JSON.");
  }
  if (typeof value !== "object" || value === null || Array.isArray(value)) throw badRequest("The body must be an object.");
  return value as Fields;
}

/** An IPv4 address, or the /64 network of an IPv6 one, which a single person can have all of. */
export function network(address: string): string {
  if (!address.includes(":")) return address;
  const [start = "", end] = address.split("::");
  const groups = start === "" ? [] : start.split(":");
  const rest = end ? end.split(":") : [];
  while (end !== undefined && groups.length + rest.length < 8) groups.push("0");
  return [...groups, ...rest].slice(0, 4).join(":");
}
