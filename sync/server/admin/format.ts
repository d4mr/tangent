export const MINUTE = 60_000;
export const HOUR = 60 * MINUTE;
export const DAY = 24 * HOUR;

export const count = (number: number) => number.toLocaleString("en");
export const many = (number: number, one: string) => `${count(number)} ${one}${number === 1 ? "" : "s"}`;

/** The number and its unit apart, because they're not equally important. */
export function measure(bytes: number): [string, string] {
  const units = ["B", "KB", "MB", "GB", "TB"];
  let unit = 0;
  for (; bytes >= 1024 && unit < units.length - 1; unit++) bytes /= 1024;
  return [unit === 0 || bytes >= 100 ? String(Math.round(bytes)) : String(Number(bytes.toFixed(1))), units[unit]!];
}
export const size = (bytes: number) => measure(bytes).join(" ");

export function percent(part: number, whole: number): string {
  const value = whole > 0 ? (part / whole) * 100 : 0;
  return value > 0 && value < 1 ? "<1%" : `${Math.round(value)}%`;
}

export const date = (time: number) => new Date(time).toLocaleString("en", { dateStyle: "medium", timeStyle: "short" });
export const day = (time: number) => new Date(time).toLocaleDateString("en", { dateStyle: "medium" });
export const clock = (time: number) => new Date(time).toLocaleTimeString("en", { hour: "2-digit", minute: "2-digit", hourCycle: "h23" });

export function ago(time: number, now: number): string {
  const past = Math.max(0, now - time);
  if (past < MINUTE) return "Just now";
  if (past < HOUR) return `${Math.floor(past / MINUTE)}m ago`;
  if (past < DAY) return `${Math.floor(past / HOUR)}h ago`;
  return past < 30 * DAY ? `${Math.floor(past / DAY)}d ago` : day(time);
}
