// npm run local: a server on this computer for trying out clients. It keeps everything in memory, and sends no emails: read them at /test/mail.
import { startServer } from "./server.ts";

const { url } = await startServer({ port: Number(process.env.PORT ?? 8787) });
console.log(`The sync server runs at ${url}. Emails to an address:\ncurl ${url}/test/mail -d '{"to": "ada@example.com"}'`);
