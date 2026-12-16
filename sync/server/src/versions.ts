// Which version of which app calls, and stopping one that damages data (section 9.4).
import { badRequest, updateNeeded } from "./wire.ts";

export type Version = `${number}.${number}.${number}`;
/** The versions of an app from `from`, or the first one, up to the last one before `before`. */
export type Stopped = { app: string; from?: Version; before: Version };

const APP = /^([A-Za-z0-9][\w.-]{0,39})\/(\d{1,6}\.\d{1,6}\.\d{1,6})$/;

/** A wrong entry in the configuration throws, so that it can't look as if it worked. */
const parts = (version: string) => {
  const parts = version.split(".").map(Number);
  if (parts.length !== 3 || !parts.every(Number.isInteger)) throw new Error("STOPPED_VERSIONS has something that isn't a version");
  return parts;
};
const isBefore = (a: string, b: string) => {
  const [one, two] = [parts(a), parts(b)];
  const i = one.findIndex((part, i) => part !== two[i]);
  return i >= 0 && one[i]! < two[i]!;
};

/** Every call names the app and its version: `Sync-App: Tangent/1.2.0`. */
export function appOf(request: Request): { name: string; version: string } {
  const [, name, version] = APP.exec(request.headers.get("sync-app") ?? "") ?? [];
  if (!name || !version) throw badRequest("The header Sync-App must name the app and its version, such as Tangent/1.2.0.");
  return { name, version };
}

export function checkVersion({ name, version }: ReturnType<typeof appOf>, stopped: Stopped[]): void {
  for (const { app, from = "0.0.0", before } of stopped)
    if (app.toLowerCase() === name.toLowerCase() && !isBefore(version, from) && isBefore(version, before)) throw updateNeeded();
}
