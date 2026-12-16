// Receives the emails that a deployed test server really sends, so that tests can find the codes in them (README.md, "Staging").
import { DurableObject, WorkerEntrypoint } from "cloudflare:workers";
import PostalMime from "postal-mime";

interface Env { INBOX: DurableObjectNamespace<Inbox>; KEY: string }
interface Letter { to: string; subject: string; text: string }

const DAY = 86_400_000;

export class Inbox extends DurableObject<Env> {
  constructor(state: DurableObjectState, env: Env) {
    super(state, env);
    state.storage.sql.exec("CREATE TABLE IF NOT EXISTS letters (number INTEGER PRIMARY KEY, at INTEGER NOT NULL, recipient TEXT NOT NULL, subject TEXT NOT NULL, text TEXT NOT NULL)");
  }

  add({ to, subject, text }: Letter) {
    this.ctx.storage.sql.exec("DELETE FROM letters WHERE at < ?", Date.now() - DAY);
    this.ctx.storage.sql.exec("INSERT INTO letters (at, recipient, subject, text) VALUES (?, ?, ?, ?)", Date.now(), to.toLowerCase(), subject, text);
  }

  read(to: string): Letter[] {
    const rows = this.ctx.storage.sql.exec<{ recipient: string; subject: string; text: string }>(
      "SELECT recipient, subject, text FROM letters WHERE recipient = ? ORDER BY number", to.toLowerCase());
    return rows.toArray().map(({ recipient, subject, text }) => ({ to: recipient, subject, text }));
  }
}

/** Takes the place of Cloudflare's email service in `--mode staging-testing`. A new account may only send 200 real emails a day. */
export class Outbox extends WorkerEntrypoint<Env> {
  async send({ to, subject, text }: Letter) {
    await this.env.INBOX.getByName("all").add({ to, subject, text });
  }
}

export default {
  async email(message: ForwardableEmailMessage, env: Env) {
    const { subject, text } = await PostalMime.parse(message.raw);
    await env.INBOX.getByName("all").add({ to: message.to, subject: subject ?? "", text: text ?? "" });
  },

  async fetch(request: Request, env: Env) {
    const isRead = request.method === "POST" && new URL(request.url).pathname === "/mail";
    if (!isRead || env.KEY.length < 32 || request.headers.get("authorization") !== `Bearer ${env.KEY}`) return new Response(null, { status: 404 });
    const { to } = await request.json<{ to: string }>();
    return Response.json(await env.INBOX.getByName("all").read(to), { headers: { "cache-control": "no-store" } });
  },
};
