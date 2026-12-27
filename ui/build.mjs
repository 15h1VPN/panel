import { build } from "esbuild";
import { compile, compileModule } from "svelte/compiler";
import fs from "node:fs";
import path from "node:path";
import { createRequire } from "node:module";

const out = await build({
  entryPoints: ["src/main.js"],
  bundle: true,
  format: "esm",
  write: false,
  conditions: ["svelte", "browser"],
  loader: { ".css": "css" },
  plugins: [
    {
      name: "dedupe-svelte",
      setup(plugin) {
        const require = createRequire(import.meta.url);
        const svelteRoot = path.dirname(require.resolve("svelte/package.json"));
        const svelteExports = JSON.parse(fs.readFileSync(path.join(svelteRoot, "package.json"), "utf8")).exports;
        plugin.onResolve({ filter: /^svelte(\/|$)/ }, (args) => {
          const key = args.path === "svelte" ? "." : "." + args.path.slice("svelte".length);
          const entry = svelteExports[key];
          if (typeof entry === "string") return { path: path.join(svelteRoot, entry) };
          const target = entry?.browser ?? entry?.default ?? Object.values(entry ?? {})[0];
          if (!target) throw new Error(`No svelte export for ${args.path}`);
          return { path: path.join(svelteRoot, target) };
        });
      },
    },
    {
      name: "svelte-runes-js",
      setup(plugin) {
        plugin.onLoad({ filter: /\.svelte\.js$/ }, async (args) => {
          const source = await fs.promises.readFile(args.path, "utf8");
          const res = compileModule(source, { filename: args.path, generate: "client" });
          return { contents: res.js.code, loader: "js" };
        });
      },
    },
    {
      name: "svelte",
      setup(plugin) {
        plugin.onLoad({ filter: /\.svelte$/ }, async (args) => {
          const source = await fs.promises.readFile(args.path, "utf8");
          const res = compile(source, {
            filename: args.path,
            generate: "client",
            css: "injected",
            runes: true,
          });
          if (res.warnings.length) {
            console.warn(res.warnings.map((w) => w.message).join("\n"));
          }
          return { contents: res.js.code, loader: "js" };
        });
      },
    },
  ],
});

function inlineCss(srcFile) {
  let css = fs.readFileSync(srcFile, "utf8");
  css = css.replace(/url\((\.\/files\/[^)]+)\)/g, (_, rel) => {
    const asset = path.resolve(path.dirname(srcFile), rel);
    const data = fs.readFileSync(asset).toString("base64");
    return `url(data:font/woff2;base64,${data})`;
  });
  return css;
}

const iris = fs.readFileSync("node_modules/crystallix-ui/dist/src/iris.css", "utf8");
const fonts = [
  "node_modules/@fontsource-variable/unbounded/index.css",
  "node_modules/@fontsource/ibm-plex-mono/latin-400.css",
  "node_modules/@fontsource/ibm-plex-mono/cyrillic-400.css",
]
  .filter((f) => fs.existsSync(f))
  .map(inlineCss)
  .join("\n");

const panelCss = `
:root { color-scheme: dark; }
body { max-width: 1180px; margin: 0 auto; padding: 28px; background: var(--cx-bg); color: var(--cx-fg); font: 16px var(--cx-mono); }
header { display: flex; align-items: center; justify-content: space-between; gap: 16px; flex-wrap: wrap; padding-bottom: 20px; border-bottom: 1px solid var(--cx-line); margin-bottom: 24px; }
header strong { font: 800 30px var(--cx-display); letter-spacing: -0.06em; transform: skew(-8deg); color: var(--cx-acid); }
header span { color: var(--cx-muted); }
h1, h2 { font-family: var(--cx-display); letter-spacing: -0.04em; margin: 0 0 20px; }
h1 { font-size: clamp(34px, 6vw, 56px); color: var(--cx-acid); }
h2 { font-size: 26px; }
.login { max-width: 460px; margin: 12vh auto; padding: 28px; background: var(--cx-panel); border: 1px solid var(--cx-line); display: grid; gap: 16px; }
table { width: 100%; border-collapse: collapse; margin-top: 18px; font-size: 14px; }
th, td { text-align: left; padding: 10px; border-bottom: 1px solid #3a3c42; }
th { color: var(--cx-muted); font-weight: 400; font-family: var(--cx-mono); }
select { background: var(--cx-bg); color: var(--cx-fg); border: 1px solid var(--cx-line); padding: 10px; font: 14px var(--cx-mono); min-height: 42px; }
code { color: var(--cx-acid); font: 14px var(--cx-mono); overflow-wrap: anywhere; }
label { display: grid; gap: 8px; margin-bottom: 14px; }
.cx-row { display: flex; align-items: center; gap: 14px; flex-wrap: wrap; padding: 12px 0; border-bottom: 1px solid #30323a; }
[role=alert] { color: var(--cx-error); }
`;

const html = `<!doctype html>
<html lang="ru">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>15h1VPN</title>
<style>${fonts}\n${iris}\n${panelCss}</style>
</head>
<body>
<div id="app"></div>
<script type="module">${out.outputFiles[0].text}</script>
</body>
</html>`;
fs.mkdirSync("dist", { recursive: true });
fs.writeFileSync("dist/index.html", html);
console.log(html.length);
