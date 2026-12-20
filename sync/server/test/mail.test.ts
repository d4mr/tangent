import assert from "node:assert/strict";
import test from "node:test";
import * as mail from "../src/mail.ts";

const to = "lena@example.test";
const phone = "Lena’s phone";
const until = Date.UTC(2027, 0, 19);
const digits = "018253";

const examples = [
  ...(["sign-up", "new-address", "recover", "account", "sign-in"] as const).map(p => mail.code(to, p, digits)),
  mail.noAccount(to), mail.newDevice(to, phone), mail.passwordChanged(to, phone, until),
  mail.passwordReset(to, phone, until), mail.changeUndone(to, phone),
  mail.devicesSignedOut(to, [phone, "Home Mac"]), mail.recoveryKeyChanged(to),
  mail.addressChanged(to, "home@example.test"), mail.changeRequested(to, "email", until),
  mail.changeRequested(to, "recovery-key", until), mail.masterKeyReplaced(to), mail.eraseRequested(to, until),
];

async function delivered(letter: mail.Letter) {
  const sent: Required<mail.Letter>[] = [];
  await mail.cloudflareMailer({ async send(message: unknown) {
    sent.push(message as Required<mail.Letter>);
    return { messageId: "local" };
  } }, "sender@example.test").send(letter);
  assert.equal(sent.length, 1);
  return sent[0];
}

test("every account email has both parts and only the static Tangent image", async () => {
  for (const example of examples) {
    const { subject, html, text } = await delivered(example);
    assert.equal(subject, example.subject);
    assert.match(html, /<html [^>]*lang="en"/);
    assert.equal(html.match(/<img /g)?.length, 1);
    assert.match(html, /<img [^>]*alt="/);
    assert.doesNotMatch(html, /<a |(?:href|src)="(?!https:\/\/tangent\.place\/favicon-96x96\.png")/);
    for (const part of [html, text]) {
      assert.doesNotMatch(part, /\{\{|\}\}|E_[A-Z_]+|code_needed|key_proof|device_id|\/api\/t\//);
      assert.ok(part.includes("Tangent"));
      assert.equal(part.split(digits).length - 1, subject === "Your Tangent Sync code" ? 1 : 0);
      if (example.text.includes(digits)) {
        assert.match(part, /10 minutes/);
        assert.match(part, /ignore this email|someone knows your password/);
      }
      if (example.text.includes(phone)) assert.ok(part.includes(phone));
      if (example.text.includes("19 January")) assert.ok(part.includes("19 January 2027"));
    }
  }
});

test("device names are text, even when they resemble HTML or another slot", async () => {
  const name = '<img src="bad"> & {{reason}} $&';
  const { html, text } = await delivered(mail.newDevice(to, name));
  assert.ok(text.includes(name));
  assert.ok(html.includes('&lt;img src="bad"&gt; &amp; {{reason}} $&amp;'));
  assert.equal(html.match(/<img /g)?.length, 1);
});

test("a queued notice from an older server keeps its recipient and body", async () => {
  const old = { to, subject: "Devices were signed out", text: "Home Mac\n\nTangent Sync\n" };
  const message = await delivered(old);
  assert.equal(message.to, old.to);
  assert.equal(message.subject, old.subject);
  assert.ok(message.text.startsWith(old.text));
  assert.match(message.html, /Home Mac/);
  assert.doesNotMatch(message.html, /class="digits"/);
});

test("notices about a full sign-out do not assume another device is still signed in", async () => {
  for (const letter of [mail.changeUndone(to, phone), mail.masterKeyReplaced(to)]) {
    const { html, text } = await delivered(letter);
    for (const part of [html, text]) {
      assert.match(part, /contact Tangent support/);
      assert.doesNotMatch(part, /sign out the others/);
    }
  }
});
