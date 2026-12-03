// SPDX-License-Identifier: MIT OR Apache-2.0
/**
 * A small JSON Schema 2020-12 validator for the tests: exactly the keywords that
 * `schema/scene-graph.json` and the `p` builder emit. An unknown keyword throws, so a generator
 * change that this validator would silently ignore fails the tests instead.
 */

type Json = null | boolean | number | string | Json[] | { [key: string]: Json };
type Schema = boolean | { [key: string]: Json };

const ANNOTATIONS = new Set(["$schema", "$defs", "title", "description", "default", "examples"]);

/** Every problem found, as `"<JSON Pointer>: <message>"`; empty when `value` is valid. */
export function validate(schema: Schema, value: unknown): string[] {
  const root = schema;
  const errors: string[] = [];

  function resolve(ref: string): Schema {
    const prefix = "#/$defs/";
    if (!ref.startsWith(prefix) || typeof root !== "object") {
      throw new Error(`unsupported $ref ${ref}`);
    }
    const defs = root.$defs as Record<string, Schema> | undefined;
    const target = defs?.[ref.slice(prefix.length)];
    if (target === undefined) {
      throw new Error(`unresolved $ref ${ref}`);
    }
    return target;
  }

  function typeOf(v: unknown): string {
    if (v === null) return "null";
    if (Array.isArray(v)) return "array";
    if (typeof v === "number") return Number.isInteger(v) ? "integer" : "number";
    return typeof v;
  }

  function check(s: Schema, v: unknown, path: string, out: string[]): void {
    if (s === true) return;
    if (s === false) {
      out.push(`${path}: not allowed`);
      return;
    }
    for (const key of Object.keys(s)) {
      if (ANNOTATIONS.has(key) || key.startsWith("x-cutweave-")) continue;
      const k = s[key] as Json;
      switch (key) {
        case "$ref":
          check(resolve(k as string), v, path, out);
          break;
        case "type": {
          const types = Array.isArray(k) ? (k as string[]) : [k as string];
          const t = typeOf(v);
          if (!types.some((want) => want === t || (want === "number" && t === "integer"))) {
            out.push(`${path}: expected ${types.join(" or ")}, got ${t}`);
          }
          break;
        }
        case "const":
          if (JSON.stringify(v) !== JSON.stringify(k))
            out.push(`${path}: expected ${JSON.stringify(k)}`);
          break;
        case "enum":
          if (!(k as Json[]).some((e) => JSON.stringify(e) === JSON.stringify(v))) {
            out.push(`${path}: not one of ${JSON.stringify(k)}`);
          }
          break;
        case "pattern":
          if (typeof v === "string" && !new RegExp(k as string, "u").test(v)) {
            out.push(`${path}: does not match ${k as string}`);
          }
          break;
        case "minLength":
          if (typeof v === "string" && v.length < (k as number)) out.push(`${path}: too short`);
          break;
        case "maxLength":
          if (typeof v === "string" && v.length > (k as number)) out.push(`${path}: too long`);
          break;
        case "minimum":
          if (typeof v === "number" && v < (k as number)) out.push(`${path}: below ${k as number}`);
          break;
        case "maximum":
          if (typeof v === "number" && v > (k as number)) out.push(`${path}: above ${k as number}`);
          break;
        case "minItems":
          if (Array.isArray(v) && v.length < (k as number)) out.push(`${path}: too few items`);
          break;
        case "maxItems":
          if (Array.isArray(v) && v.length > (k as number)) out.push(`${path}: too many items`);
          break;
        case "required":
          if (isObject(v)) {
            for (const name of k as string[]) {
              if (!(name in v)) out.push(`${path}/${name}: required`);
            }
          }
          break;
        case "properties":
          if (isObject(v)) {
            const props = k as Record<string, Schema>;
            for (const [name, sub] of Object.entries(props)) {
              if (name in v) check(sub, v[name], `${path}/${name}`, out);
            }
          }
          break;
        case "additionalProperties":
          if (isObject(v)) {
            const known = (s.properties ?? {}) as Record<string, unknown>;
            for (const name of Object.keys(v)) {
              if (!(name in known)) check(k as Schema, v[name], `${path}/${name}`, out);
            }
          }
          break;
        case "prefixItems":
          if (Array.isArray(v)) {
            (k as Schema[]).forEach((sub, i) => {
              if (i < v.length) check(sub, v[i], `${path}/${i}`, out);
            });
          }
          break;
        case "items":
          if (Array.isArray(v)) {
            const start = Array.isArray(s.prefixItems) ? s.prefixItems.length : 0;
            for (let i = start; i < v.length; i++) check(k as Schema, v[i], `${path}/${i}`, out);
          }
          break;
        case "oneOf":
        case "anyOf": {
          const branches = (k as Schema[]).map((sub) => {
            const sink: string[] = [];
            check(sub, v, path, sink);
            return sink;
          });
          const passing = branches.filter((b) => b.length === 0).length;
          if (passing === 0) {
            const best = branches.reduce((a, b) => (b.length < a.length ? b : a));
            out.push(`${path}: matches no ${key} branch (closest: ${best.join("; ")})`);
          } else if (key === "oneOf" && passing > 1) {
            out.push(`${path}: matches ${passing} oneOf branches`);
          }
          break;
        }
        default:
          throw new Error(`the test validator does not know the keyword ${key} (at ${path})`);
      }
    }
  }

  check(schema, value, "", errors);
  return errors;
}

function isObject(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}
