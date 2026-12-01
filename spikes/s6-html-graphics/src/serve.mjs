// SPDX-License-Identifier: GPL-3.0-or-later
// The one place that decides what a composition may load. Both renderers route every request
// through resolve(): only https://gfx.cutweave.invalid/<path> is served, from the composition's
// own folder (real path checked, no symlinks out, no ..), with a CSP on documents. Everything
// else is refused and logged by the caller.
import { existsSync, readFileSync, realpathSync, statSync } from "node:fs";
import { extname, join, resolve as resolvePath, sep } from "node:path";

export const ORIGIN = "https://gfx.cutweave.invalid";

const MIME = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".mjs": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".json": "application/json",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".jpg": "image/jpeg",
  ".jpeg": "image/jpeg",
  ".webp": "image/webp",
  ".gif": "image/gif",
  ".ttf": "font/ttf",
  ".otf": "font/otf",
  ".woff": "font/woff",
  ".woff2": "font/woff2",
  ".txt": "text/plain; charset=utf-8",
};

// Defence in depth on top of request interception: nothing but the composition's own origin,
// inline scripts and styles (compositions are single files), data: and blob: URLs.
export const CSP = [
  "default-src 'self' data: blob:",
  "script-src 'self' 'unsafe-inline' 'unsafe-eval' blob:",
  "style-src 'self' 'unsafe-inline'",
  "img-src 'self' data: blob:",
  "font-src 'self' data:",
  "media-src 'self' data: blob:",
  "connect-src 'self'",
  "worker-src 'none'", // workers would run outside the frame runtime (real clock, unseeded RNG)
  "frame-src 'self' blob: data:",
  "object-src 'none'",
  "base-uri 'none'",
  "form-action 'none'",
].join("; ");

/**
 * @param {string} compDir composition folder
 * @param {string} url requested URL
 * @param {{csp?: boolean, extra?: Record<string, Buffer>}} opts
 * @returns {{ok: true, status: number, body: Buffer, headers: Record<string,string>} | {ok: false, reason: string}}
 */
export function resolve(compDir, url, opts = {}) {
  let u;
  try {
    u = new URL(url);
  } catch {
    return { ok: false, reason: "bad-url" };
  }
  if (`${u.protocol}//${u.host}` !== ORIGIN) return { ok: false, reason: "foreign-origin" };
  let path;
  try {
    path = decodeURIComponent(u.pathname);
  } catch {
    return { ok: false, reason: "bad-path" };
  }
  if (opts.extra && Object.hasOwn(opts.extra, path)) {
    return { ok: true, status: 200, body: opts.extra[path], headers: { "Content-Type": "image/png" } };
  }
  if (path.endsWith("/")) path += "index.html";
  if (path.includes("\0") || path.split(/[\\/]/).includes("..")) return { ok: false, reason: "traversal" };
  const root = realpathSync(compDir);
  const file = resolvePath(root, `.${path}`);
  if (file !== root && !file.startsWith(root + sep)) return { ok: false, reason: "outside-root" };
  if (!existsSync(file)) return { ok: true, status: 404, body: Buffer.from("not found"), headers: {} };
  const real = realpathSync(file);
  if (!real.startsWith(root + sep)) return { ok: false, reason: "symlink-outside-root" };
  if (!statSync(real).isFile()) return { ok: true, status: 404, body: Buffer.from("not found"), headers: {} };
  const ext = extname(real).toLowerCase();
  const headers = { "Content-Type": MIME[ext] ?? "application/octet-stream", "Cache-Control": "no-store" };
  if (ext === ".html" && opts.csp !== false) headers["Content-Security-Policy"] = CSP;
  return { ok: true, status: 200, body: readFileSync(real), headers };
}

export function compDir(nameOrPath, comps) {
  const p = existsSync(nameOrPath) ? nameOrPath : join(comps, nameOrPath);
  if (!existsSync(join(p, "index.html"))) throw new Error(`no index.html in ${p}`);
  return resolvePath(p);
}
