// What the server writes to people (section 6.5), and how it's sent.
import type { Purpose } from "./codes.ts";
import { report } from "./report.ts";
import { undeliverable } from "./wire.ts";

export interface Letter { to: string; subject: string; text: string }

export interface Mailer {
  /** Resolves once the letter is accepted. Throws `undeliverable` if it's no use to try again soon, and anything else if it is. */
  send(letter: Letter): Promise<void>;
}

const write = (to: string, subject: string, ...paragraphs: string[]): Letter => ({
  to,
  subject,
  text: [...paragraphs, "Tangent Sync"].join("\n\n") + "\n",
});

const day = (time: number) =>
  new Date(time).toLocaleDateString("en-GB", { day: "numeric", month: "long", year: "numeric", timeZone: "UTC" });

const NOT_YOU = "If this was you, there's nothing to do. If it wasn't, change your password on one of your devices and sign out the others.";

const REASONS: Record<Purpose, string> = {
  "sign-up": "Here is your code to set up Tangent Sync:",
  "new-address": "Here is your code to use this address for Tangent Sync:",
  recover: "Here is your code to set a new password for Tangent Sync:",
  account: "Here is your code to change your Tangent Sync account:",
  "sign-in": "Your password was used to sign in on a new device. If that's you, here is your code:",
};

export const code = (to: string, purpose: Purpose, digits: string) =>
  write(
    to,
    "Your Tangent Sync code",
    REASONS[purpose],
    digits,
    "It works once, for 10 minutes. Don't give it to anyone.",
    purpose === "sign-in"
      ? "If it isn't you, someone knows your password. Change it on one of your devices."
      : "If you didn't ask for it, you can ignore this email.",
  );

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
    "The password of your Tangent Sync account was changed on this device:",
    device,
    `If this wasn't you, you can undo it until ${day(undoUntil)}. Choose “Forgot password” in the app and use your previous password.`,
  );

export const passwordReset = (to: string, device: string, undoUntil: number) =>
  write(
    to,
    "A new password was set",
    "Someone set a new password for your Tangent Sync account without the current one, on this device:",
    device,
    "All other devices were signed out.",
    `If this wasn't you, you can undo it until ${day(undoUntil)}. Choose “Forgot password” in the app and use your previous password.`,
  );

export const changeUndone = (to: string, device: string) =>
  write(
    to,
    "A password change was undone",
    "Your previous password was used to undo a change and to set a new password, on this device:",
    device,
    "All other devices were signed out.",
  );

export const devicesSignedOut = (to: string, devices: string[]) =>
  write(to, "Devices were signed out", "These devices were signed out of your Tangent Sync account:", devices.join("\n"), NOT_YOU);

export const recoveryKeyChanged = (to: string) =>
  write(to, "You have a new recovery key", "The recovery key of your Tangent Sync account was replaced. The old one no longer works.", NOT_YOU);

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
  async send({ to, subject, text }) {
    try {
      await binding.send({ from: { email: from, name: "Tangent Sync" }, to, subject, text });
    } catch (error) {
      if (!REFUSED.includes((error as { code?: string }).code ?? "")) throw error;
      report("sending an email", error);
      throw undeliverable();
    }
  },
});
