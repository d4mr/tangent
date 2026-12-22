// Run a loopback lab snapshot only. Usage: node scripts/test-onboarding-sync.mjs
// EVIDENCE RUNNER [args ...]. The runner accepts a gtest filter followed by
// launcher flags. Each scenario gets a fresh browser process and profile.
import { spawn } from "node:child_process";
import { once } from "node:events";
import { existsSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { createServer as httpServer } from "node:http";
import { createServer, connect } from "node:net";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { setTimeout as pause } from "node:timers/promises";

const [, , folder, runner, ...args] = process.argv;
if (!runner) throw Error("Pass an evidence folder and a browser test runner");
const launch = resolve(runner);
const root = resolve(folder);
mkdirSync(root, { recursive: true });
process.chdir(fileURLToPath(new URL("../sync/server", import.meta.url)));
const { startServer } = await import("../sync/server/test/server.ts");
const server = await startServer();
let active;
const inbox = process.env.TANGENT_INBOX_ONLY;
let message;
let ahead = 0;
const mailbox = httpServer((request, response) => {
  response.setHeader("Cache-Control", "no-store");
  response.setHeader("Content-Type", "text/html; charset=utf-8");
  response.end(request.url === "/inbox" && message
    ? `<title>Inbox</title><h1>Inbox</h1><p>Your Tangent code is <code>${message}</code></p>`
    : "");
});
const sockets = new Set();
// Count even a connection without a request. The gate can also withhold a
// response or drop the connection, without changing the server or browser.
const gate = createServer(async socket => {
  const dir = active;
  if (!dir) return socket.destroy();
  sockets.add(socket);
  socket.on("close", () => sockets.delete(socket));
  socket.on("error", () => socket.destroy());
  writeFileSync(dir + "/contacted", "");
  if (existsSync(dir + "/offline")) return socket.destroy();
  while (!socket.destroyed && existsSync(dir + "/hold")) await pause(25);
  if (socket.destroyed) return;
  const upstream = connect(Number(new URL(server.url).port), "127.0.0.1");
  upstream.on("error", () => socket.destroy());
  socket.on("close", () => upstream.destroy());
  socket.pipe(upstream).pipe(socket);
});
try {
  if (inbox) {
    mailbox.listen(0, "127.0.0.1");
    await once(mailbox, "listening");
  }
  gate.listen(53613, "127.0.0.1");
  await once(gate, "listening");
  for (const appearance of ["Dark", "Light"]) {
    const retry = ["Create", "Wrong", "Offline"];
    const journeys = process.env.TANGENT_RETRY_ONLY ? retry : [...retry, "Leave", "SignIn", "Decline"];
    for (const source of ["", "Settings"]) {
      const email = "made.up.address.for.onboarding." + (source + appearance).toLowerCase() + "@example.test";
      let codes = 0;
      for (const name of inbox ? ["Create", "SignIn", "Close", "Quit"] : source ? retry : journeys) {
        const dir = active = root + "/" + appearance + "-" + source + name;
        mkdirSync(dir);
        message = undefined;
        // Chromium matches the unprefixed name to both the PRE_ process
        // and its relaunch. A literal DISABLED_ filter skips the former.
        const child = spawn(launch, [...args, "TangentOnboardingReadyTest.Sync" + name,
          ...(inbox ? ["--tangent-sync-inbox=http://127.0.0.1:" + mailbox.address().port + "/inbox"] : []),
          ...(source ? ["--tangent-sync-settings"] : []),
          "--gtest_also_run_disabled_tests", "--tangent-sync-lab",
          "--tangent-sync-email=" + email, "--tangent-sync-test-dir=" + dir,
          "--tangent-sync-appearance=" + appearance], { stdio: "inherit" });
        const done = once(child, "exit");
        while (child.exitCode === null && !child.signalCode) {
          if (existsSync(dir + "/offline")) {
            for (const socket of sockets) socket.destroy();
          }
          if (existsSync(dir + "/expire")) {
            ahead += 11 * 60 * 1000;
            await server.hook("clock", { ahead });
            rmSync(dir + "/expire");
          }
          if (existsSync(dir + "/mail")) {
            const mail = await server.hook("mail", { to: email });
            const all = mail.flatMap(m => m.text.match(/^[0-9]{6}$/gm) ?? []);
            if (all.length > codes) {
              codes = all.length;
              message = all.at(-1).replace(/^(...)/, appearance === "Light" ? "$1 " : "$1-");
              writeFileSync(dir + "/digits", all.at(-1));
              rmSync(dir + "/mail");
            }
          }
          await pause(100);
        }
        for (const socket of sockets) socket.destroy();
        rmSync(dir + "/digits", { force: true });
        if (inbox) {
          if (name === "Quit" && !existsSync(dir + "/contacted"))
            throw Error("Missing pre-quit code request");
          const mail = await server.hook("mail", { to: email });
          const count = mail.flatMap(m => m.text.match(/^[0-9]{6}$/gm) ?? []).length;
          if (count !== codes) throw Error("Unexpected extra code while browsing");
        }
        if ((await done)[0] !== 0) {
          console.error(appearance + " " + source + name + " failed");
          process.exitCode = 1;
        }
      }
    }
  }
} finally {
  mailbox.close();
  gate.close();
  for (const socket of sockets) socket.destroy();
  await server.stop();
}
