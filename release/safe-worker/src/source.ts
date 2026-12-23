/**
 * Whoever knows which sites are unsafe. The browser speaks Safe Browsing v5,
 * so a source answers in those messages, whatever it speaks itself. Another
 * source (Web Risk, say, which is what Google sells to products that earn
 * money) is another implementation of this and nothing else.
 */
export interface Source {
  /** The lists it has. The browser also asks for some that nobody publishes. */
  readonly lists: ReadonlySet<string>;
  /** The answer's bytes, or undefined when there is none now. */
  ask(method: Method, request: Uint8Array): Promise<Uint8Array | undefined>;
}

export type Method = "hashLists:batchGet" | "hashes:search";
