/** What Cloudflare says about an error. None of it can contain anything personal. */
interface Details { code?: unknown; retryable?: unknown; overloaded?: unknown; remote?: unknown }

/** Logs that something broke, but never the message, because it could quote what someone sent. */
export function report(where: string, error: unknown): void {
  const { name, stack } = error instanceof Error ? error : { name: typeof error, stack: "" };
  const details = (error ?? {}) as Details;
  const known = [
    ...(/^E_[A-Z_]+$/.test(String(details.code)) ? [details.code] : []),
    ...(["retryable", "overloaded", "remote"] as const).filter((fact) => details[fact] === true),
  ];
  const frames = (stack ?? "").split("\n").filter((line) => /^\s+at /.test(line));
  console.error([[`${where} failed: ${name}`, ...known].join(" "), ...frames].join("\n"));
}
