// Makes the dashboard's page: React and StyleX, in one HTML file that loads nothing. vite.config.ts calls this for `cf`, and test/server.ts for the tests,
// so there's no output that could be out of date.
import { readFile, readdir } from "node:fs/promises";
import { join } from "node:path";
import { transformAsync } from "@babel/core";
import stylex from "@stylexjs/babel-plugin";
import { build } from "esbuild";

type Rule = Parameters<typeof stylex.processStylexRules>[0][number];
const root = import.meta.dirname;
/** What the Worker imports. */
export const PAGE = "virtual:admin-page";

/** Turns `stylex.create` into class names, and returns the CSS that belongs to them. */
async function styled(file: string): Promise<{ code: string; rules: Rule[] }> {
  const source = await readFile(file, "utf8");
  const result = await transformAsync(source, {
    filename: file, babelrc: false, configFile: false,
    parserOpts: { plugins: file.endsWith("x") ? ["typescript", "jsx"] : ["typescript"] },
    plugins: [[stylex, { dev: false, runtimeInjection: false, treeshakeCompensation: true, unstable_moduleResolution: { type: "commonJS", rootDir: root } }]],
  });
  return { code: result!.code!, rules: (result!.metadata as { stylex?: Rule[] }).stylex ?? [] };
}

export async function page(): Promise<string> {
  // All of them, and not only what the bundler asks for: tokens are inlined where they're used, so it never looks at the file that defines them.
  const files = (await readdir(root)).filter((name) => /\.tsx?$/.test(name) && name !== "build.ts").sort().map((name) => join(root, name));
  const done = new Map(await Promise.all(files.map(async (file) => [file, await styled(file)] as const)));
  const { outputFiles } = await build({
    entryPoints: [join(root, "main.tsx")], bundle: true, minify: true, write: false, format: "iife", target: "es2022", jsx: "automatic", legalComments: "none",
    define: { "process.env.NODE_ENV": '"production"' },
    plugins: [{
      name: "stylex",
      setup({ onLoad }) {
        onLoad({ filter: /\.tsx?$/ }, ({ path }) => {
          const file = done.get(path);
          return file && { contents: file.code, loader: path.endsWith("x") ? "tsx" : "ts" };
        });
      },
    }],
  });
  const css = stylex.processStylexRules([...done.values()].flatMap(({ rules }) => rules), true);
  if (!css.includes(":root")) throw new Error("The page has no colors");
  const script = outputFiles[0]!.text.replace(/<\/script/gi, "<\\/script");
  const html = await readFile(join(root, "index.html"), "utf8");
  // Functions, because "$" means something in a replacement.
  return html.replace("/* StyleX */", () => css).replace("/* React */", () => script);
}

/** For Vite. */
export const pagePlugin = {
  name: "admin-page",
  resolveId: (id: string) => (id === PAGE ? `\0${PAGE}` : undefined),
  load: async (id: string) => (id === `\0${PAGE}` ? `export default ${JSON.stringify(await page())}` : undefined),
};
