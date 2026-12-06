// Renders the social preview image (og:image) of the website into
// public/images/og.png: `pnpm run og-image` in agdb_web. Edit the texts or the
// colours below and run it again. Needs the Playwright Chromium
// (`pnpm exec playwright install chromium`).

import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "@playwright/test";

const TITLE = "agdb";
const SUBTITLE = "Application native<br>graph database";
const FOOTER = "Rust · TypeScript · Python · PHP";

const BACKGROUND = "#18181b";
const ACCENT = "#ffa02c"; // --color-agdb-400 in app/assets/css/main.css
const TEXT = "#e4e4e7";
const MUTED = "#a1a1aa";

const WIDTH = 1200;
const HEIGHT = 630;

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const output = join(root, "public/images/og.png");

const font = (weight) =>
  readFileSync(
    join(
      root,
      `node_modules/@fontsource/red-hat-display/files/red-hat-display-latin-${weight}-normal.woff2`,
    ),
  ).toString("base64");

const logo = readFileSync(join(root, "public/images/logo.svg"), "utf8")
  .replace(/<\?xml[^>]*\?>/, "")
  .replace(/<!DOCTYPE[^>]*>/, "");

const html = `<html><head><style>
@font-face { font-family: "Red Hat Display"; font-weight: 400; src: url(data:font/woff2;base64,${font(400)}); }
@font-face { font-family: "Red Hat Display"; font-weight: 600; src: url(data:font/woff2;base64,${font(600)}); }
body { margin: 0; width: ${WIDTH}px; height: ${HEIGHT}px; background: ${BACKGROUND}; display: flex; align-items: center; font-family: "Red Hat Display", sans-serif; }
.logo { width: 420px; margin: 0 40px 0 70px; }
.logo svg { width: 100%; height: auto; display: block; }
h1 { font-size: 110px; font-weight: 600; margin: 0; color: ${ACCENT}; }
p { font-size: 40px; margin: 16px 0 0; line-height: 1.3; color: ${TEXT}; }
small { display: block; margin-top: 36px; font-size: 28px; color: ${MUTED}; }
</style></head><body>
<div class="logo">${logo}</div>
<div><h1>${TITLE}</h1><p>${SUBTITLE}</p><small>${FOOTER}</small></div>
</body></html>`;

const browser = await chromium.launch();
try {
  const page = await browser.newPage({
    viewport: { width: WIDTH, height: HEIGHT },
  });
  await page.setContent(html);
  await page.evaluate(() => document.fonts.ready);
  await page.screenshot({ path: output });
  console.log(`Written ${output}`);
} finally {
  await browser.close();
}
