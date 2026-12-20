// What the server writes to people (section 6.5), and how it's sent.
import type { Purpose } from "./codes.ts";
import { codeParts, noticeParts } from "./mail-view.ts";
import { report } from "./report.ts";
import { undeliverable } from "./wire.ts";

// Codes are sent immediately. Queued notices keep just their original plain
// body, including notices queued by a previous version of the server.
export interface Letter { to: string; subject: string; text: string; html?: string }

export interface Mailer {
  /** Resolves once the letter is accepted. Throws `undeliverable` if it's no use to try again soon, and anything else if it is. */
  send(letter: Letter): Promise<void>;
}

const write = (to: string, subject: string, ...paragraphs: string[]): Letter => ({
  to,
  subject,
  text: paragraphs.join("\n\n"),
});

const day = (time: number) =>
  new Date(time).toLocaleDateString("en-GB", { day: "numeric", month: "long", year: "numeric", timeZone: "UTC" });

const NOT_YOU = "If this was you, there's nothing to do. If it wasn't, change your password on one of your devices and sign out the others.";

// These actions end every other session, so advice to use a signed-in
// device would be misleading to the person who did not make the change.
const SIGNED_OUT = "If this wasn’t you, contact Tangent support. Never send your password, codes or recovery key.";

const REASONS: Record<Purpose, string> = {
  "sign-up": "Enter this code in Tangent to set up Sync.",
  "new-address": "Enter this code in Tangent to use this email address for Sync.",
  recover: "Enter this code in Tangent to set a new Sync password.",
  account: "Enter this code in Tangent to change your Sync account.",
  "sign-in": "Someone used your password to sign in on a new device. If that was you, enter this code in Tangent.",
};

export const code = (to: string, purpose: Purpose, digits: string): Letter => ({
  to,
  subject: "Your Tangent Sync code",
  ...codeParts({
    title: "Your Sync code",
    preview: "Use this code once within 10 minutes.",
    intro: REASONS[purpose],
    digits,
    help: "Use it once within 10 minutes. Never share this code.\n\n" + (purpose === "sign-in"
      ? "If this wasn't you, someone knows your password. Change it on one of your devices."
      : "If you didn't ask for this code, you can ignore this email."),
    reason: "Tangent sent this because someone requested a Sync code for this address.",
  }),
});

export const noAccount = (to: string) =>
  write(
    to,
    "No Tangent Sync account here",
    "Someone asked for a code for a Tangent Sync account with this address, but there isn't one.",
    "If that was you, try another address. If not, you can ignore this email.",
  );

export const newDevice = (to: string, device: string) =>
  write(to, "A new device is signed in", "This device is now signed in to your Tangent Sync account:", device, NOT_YOU);

export const passwordChanged = (to: string, device: string, undoUntil: number) =>
  write(
    to,
    "Your password was changed",
    "Your Tangent Sync password changed on this device.",
    device,
    `If this wasn't you, you can undo it until ${day(undoUntil)}. Choose “Forgot password” in the app and use your previous password.`,
  );

export const passwordReset = (to: string, device: string, undoUntil: number) =>
  write(
    to,
    "A new password was set",
    "Someone reset your Tangent Sync password on this device without using your current password.",
    device,
    "All other devices were signed out.",
    `If this wasn't you, you can undo it until ${day(undoUntil)}. Choose “Forgot password” in the app and use your previous password.`,
  );

export const changeUndone = (to: string, device: string) =>
  write(
    to,
    "A password change was undone",
    "Someone used your previous password on this device to undo a change and set a new password.",
    device,
    "All other devices were signed out.",
    SIGNED_OUT,
  );

export const devicesSignedOut = (to: string, devices: string[]) =>
  write(to, "Devices were signed out", "These devices were signed out of your Tangent Sync account:", devices.join("\n"), NOT_YOU);

export const recoveryKeyChanged = (to: string) =>
  write(to, "You have a new recovery key", "Your Tangent Sync recovery key changed. The old one no longer works.", NOT_YOU);

export const addressChanged = (to: string, newAddress: string) =>
  write(to, "Your email address was changed", `Your Tangent Sync account now uses ${newAddress}.`, NOT_YOU);

export const changeRequested = (to: string, what: "recovery-key" | "email", until: number) =>
  write(
    to,
    what === "email" ? "Your email address will change" : "Your recovery key will be replaced",
    `Someone asked to ${what === "email" ? "change the email address" : "replace the recovery key"} of your Tangent Sync account. ` +
      `It will happen on ${day(until)}.`,
    "If this wasn't you, cancel it on any of your devices, and change your password.",
  );

export const masterKeyReplaced = (to: string) =>
  write(
    to,
    "Your account was secured again",
    "Your Tangent Sync account has a new encryption key, password and recovery key. All other devices were signed out.",
    SIGNED_OUT,
  );

export const eraseRequested = (to: string, until: number) =>
  write(
    to,
    "Your account will be erased",
    `Someone asked to erase your Tangent Sync account. It will happen on ${day(until)}.`,
    "To keep it, sign in before then, or choose “Keep my account” on one of your devices.",
  );

/**
 * Because of the address, not because of the server. Cloudflare sends nothing more to an address for a day after its mailbox was full, and for good
 * after it didn't exist or someone reported an email as spam. README.md says how to allow it again.
 */
const REFUSED = ["E_RECIPIENT_SUPPRESSED", "E_DELIVERY_FAILED", "E_VALIDATION_ERROR"];

/** Cloudflare Email Service. `from` must be at a domain that's set up for sending. */
export const cloudflareMailer = (binding: Pick<SendEmail, "send">, from: string): Mailer => ({
  async send({ to, subject, text, html }) {
    try {
      const parts = html ? { text, html } : noticeParts(subject, text);
      await binding.send({ from: { email: from, name: "Tangent Sync" }, to, subject, ...parts });
    } catch (error) {
      if (!REFUSED.includes((error as { code?: string }).code ?? "")) throw error;
      report("sending an email", error);
      throw undeliverable();
    }
  },
});
