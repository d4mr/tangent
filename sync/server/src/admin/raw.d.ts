/** A file as text. Vite does this for `cf`, and test/server.ts for the tests. */
declare module "*?raw" {
  const text: string;
  export default text;
}
