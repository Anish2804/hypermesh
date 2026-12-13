#!/usr/bin/env node
// WCAG 2.2 contrast gate for design tokens (both themes). Fails CI on any violation.
// Text pairs need >= 4.5:1 (AA normal text); non-text UI/graphics need >= 3:1 (SC 1.4.11).
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const css = readFileSync(fileURLToPath(new URL("../src/styles/tokens.css", import.meta.url)), "utf8");

function block(selector) {
  const start = css.indexOf(`${selector} {`);
  if (start < 0) throw new Error(`selector ${selector} not found`);
  const body = css.slice(start, css.indexOf("\n}", start));
  const out = {};
  for (const m of body.matchAll(/--hm-([a-z0-9-]+):\s*(#[0-9a-f]{6})\s*;/gi)) out[m[1]] = m[2];
  return out;
}

const hexToRgb = (h) => [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16));
const lin = (c) => {
  const s = c / 255;
  return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
};
const lum = (rgb) => 0.2126 * lin(rgb[0]) + 0.7152 * lin(rgb[1]) + 0.0722 * lin(rgb[2]);
const ratio = (a, b) => {
  const [l1, l2] = [lum(a), lum(b)].sort((x, y) => y - x);
  return (l1 + 0.05) / (l2 + 0.05);
};
// Badge background = color-mix(token 10%, surface) as rendered in the design system.
const mix = (fg, bg, p) => fg.map((c, i) => Math.round(c * p + bg[i] * (1 - p)));

const dark = block(":root");
const themes = { dark, light: { ...dark, ...block('[data-theme="light"]') } };

const textOnSurfaces = ["text", "text-muted", "text-subtle"];
const coloredText = [
  "accent", "status-filled", "status-pending", "status-failed", "status-slashed", "status-info",
  "profit", "loss", "badge-live", "badge-simulated", "badge-replay", "badge-backtest",
];
// border / border-strong are decorative separators (exempt under SC 1.4.11); controls use border-control.
const graphics = ["focus", "viz-1", "viz-2", "viz-3", "viz-4", "viz-5", "viz-6", "border-control"];
const surfaces = ["bg", "surface-1", "surface-2"];

let failures = 0;
let checks = 0;
function check(theme, label, fg, bg, min) {
  checks++;
  const r = ratio(fg, bg);
  if (r < min) {
    failures++;
    console.error(`FAIL [${theme}] ${label}: ${r.toFixed(2)} < ${min}`);
  }
}

for (const [name, t] of Object.entries(themes)) {
  const rgb = (k) => hexToRgb(t[k]);
  for (const s of surfaces) {
    for (const k of textOnSurfaces) check(name, `${k} on ${s}`, rgb(k), rgb(s), 4.5);
    for (const k of coloredText) check(name, `${k} on ${s}`, rgb(k), rgb(s), 4.5);
  }
  for (const k of coloredText) {
    check(name, `${k} on tinted badge`, rgb(k), mix(rgb(k), rgb("surface-1"), 0.1), 4.5);
  }
  for (const k of graphics) check(name, `${k} (non-text) on bg`, rgb(k), rgb("bg"), 3);
  check(name, "accent-fg on accent", rgb("accent-fg"), rgb("accent"), 4.5);
}

if (failures) {
  console.error(`${failures}/${checks} contrast checks failed`);
  process.exit(1);
}
console.log(`contrast: all ${checks} checks pass (WCAG 2.2 AA)`);
