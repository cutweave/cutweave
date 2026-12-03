# `@cutweave/compose` scene API v1

Compositions (lower thirds, titles, text animations, caption styles) are TypeScript/JSX modules written against `@cutweave/compose`. The engine transpiles them with oxc and runs them in QuickJS; each frame, `render(ctx)` returns a scene graph that the renderer draws ([arch §12](../01-architecture.md#12-programmable-compositions-cutweave-compose--remotion-inspired-original-implementation), [ADR-0012](../adr/0012-compositions-runtime.md)). Package `packages/compose-runtime`, licensed MIT OR Apache-2.0 ([ADR-0011](../adr/0011-licensing.md)); WP-3B.02.

**Status: v1, API approved by the product owner on 2026-12-03.** Everything in the WBS scope is here and nothing else; ideas beyond it are under [Suggestions](#suggestions-not-in-v1).

## Example (architecture §12)

```tsx
import { defineComposition, p, interpolate, spring, Text, Rect, Group } from "@cutweave/compose";

export default defineComposition({
  id: "acme.lower-third",
  props: p.object({ name: p.string(), title: p.string(), accent: p.color().default("#7c5cff") }),
  duration: 4,
  render: ({ frame, fps, props, size }) => {
    const x = spring({ frame, fps, from: -400, to: 80 });
    const o = interpolate(frame, [100, 120], [1, 0], { clamp: true });
    return (
      <Group opacity={o} x={x} y={size.h - 220}>
        <Rect w={520} h={110} radius={18} fill={props.accent} />
        <Text x={24} y={18} font="Inter 700" size={42}>{props.name}</Text>
        <Text x={24} y={66} font="Inter 400" size={26} opacity={0.85}>{props.title}</Text>
      </Group>
    );
  },
});
```

The same text is [`packages/compose-runtime/examples/lower-third.tsx`](../../packages/compose-runtime/examples/lower-third.tsx), which `tsc --strict` compiles; a test fails if this block, the one in §12 and that file differ, and renders frames 0, 60 and 119 against the scene-graph schema. The bar springs in from x = −400 to 80 and fades out over frames 100 to 120.

## Exports

`@cutweave/compose`:

| Export | Purpose |
|---|---|
| `defineComposition({ id, props, duration, render })` | Declares a composition; the module exports the result as default. |
| `p` | Props schema builder; emits JSON Schema 2020-12 with `x-cutweave-ui` hints ([below](#props-p)). |
| `interpolate(value, input, output, { clamp, easing })` | Maps a number through piecewise-linear stops, eased per segment, clamped by default. |
| `spring({ frame, fps, from, to, stiffness, damping, mass })` | A damped spring from `from` to `to`, in closed form. |
| `Easing` | Easing curves: `linear`, `ease`, `easeIn`, `easeOut`, `easeInOut`, `cubicBezier(x1, y1, x2, y2)`, `backIn/Out/InOut`, `elasticIn/Out/InOut`, `bounceIn/Out/InOut`. |
| `Group` | Container: places, turns, scales, fades and blends its children as one. |
| `Rect` | Rectangle with optional rounded corners. |
| `Ellipse` | Ellipse filling its box. |
| `Path` | Vector outline in SVG path syntax, filled and/or stroked, dashed. |
| `Text` | Text laid out and drawn by the engine; its children are the text. |
| `Image` | Still picture from the project or a pack, by asset id. |
| `Video` | Video frame from the project or a pack, by asset id and source time. |
| `EffectRef` | Applies a plugin effect (by contribution reference) to its children. |
| `Mask` | Shows its children only where the mask nodes are opaque (or bright). |
| `Fragment`, `createElement` | JSX plumbing (`<>…</>`, and the factory transpilers emit for a key after a spread). Not for direct use. |

Types: `Composition`, `CompositionDefinition`, `RenderContext`, `SeriesStep`, `Size`, `PropSchema`, `NumberSchema`, `ObjectSchema`, `InferProps`, `JsonSchema`, `AssetKind`, `EasingFunction`, `InterpolateOptions`, `SpringOptions`, `SceneGraph`, `SceneNode`, `SceneChild`, `TextContent`, `NodeKind`, `NodeProps<K>`, `NodeOf<K>`, `Paint`, `Color`, `LinearGradient`, `RadialGradient`, `GradientStop`, `Vec2`, `BlendMode`, `ClipRect`, `Json`.

`@cutweave/compose/jsx-runtime` (set `jsxImportSource: "@cutweave/compose"`): `jsx`, `jsxs`, `Fragment` and the `JSX` types. JSX calls components immediately and yields plain objects: no DOM, no state, no re-rendering. Lower-case tags are errors; `key` is accepted and ignored.

`@cutweave/compose/host` (the engine only, [below](#host-entry)): `describe(def)`, `renderFrame(def, input)`, `SCENE_GRAPH_VERSION`, and the types `FrameInput` and `CompositionDescription`.

## `defineComposition`

| Field | Value |
|---|---|
| `id` | Contribution id, the plugin-manifest grammar: two or more lower-case dot-separated parts of letters, digits, `-` and `_` (`acme.lower-third`), at most 128 characters. |
| `props` | A `p.object({…})`. Optional: none means no props. |
| `duration` | Length of a new instance in **seconds** (an instance can then be made longer or shorter). |
| `render(ctx)` | Draws one frame: a pure function of `ctx` returning nodes, an array of nodes, or `null`. |

A bad id, a duration that is not a positive number, a missing `render` or `props` that are not a `p.object` throw when the module loads.

## The render context

| `ctx.` | Value |
|---|---|
| `frame` | The frame, counted from 0 at the start of the instance (or of the `seq`). |
| `time` | Seconds since the start: `frame / fps`. |
| `fps` | Frames per second of the sequence: a composition has no frame rate of its own. |
| `duration` | Length of the instance (or of the `seq`) in seconds: `frames / fps`. |
| `progress` | `frame / (frames − 1)`, clamped to 0..1: exactly 0 on the first frame and 1 on the last. A one-frame instance has progress 1. |
| `size` | The canvas `{ w, h }` in scene pixels: the unit of every coordinate. |
| `props` | The props at this frame (keyframes resolved by the host), defaults filled in. |
| `random(seed)` | A number in [0, 1) for a number or string seed: the same on every frame and machine, different per item ([algorithm](#random)). |
| `seq(from, duration, fn)` | `fn(local)` while the time is in [`from`, `from + duration`) seconds, else `null`. `local` is a context whose clock starts at 0. |
| `series(steps)` | Plays `[{ duration, render }, …]` one after another from time 0, each like `seq`; `null` after the last. |

`seq` and `series` count in whole frames, like an instance on the timeline: a span starts on the first frame at or after its start time (a time within 10⁻⁶ of a frame of a boundary counts as on it, so 1/3 s at 30 fps is frame 10), and its local `frame`, `time`, `duration` and `progress` follow the rules above. They nest. Everything on `ctx` is read-only data or a pure function, also when destructured.

## Props: `p`

| Builder | JSON Schema | `x-cutweave-ui` |
|---|---|---|
| `p.string()` | `{"type": "string"}` | `widget: "text"` |
| `p.number()` | `{"type": "number"}` | `widget: "number"`, `animatable: true` |
| `p.bool()` | `{"type": "boolean"}` | `widget: "toggle"` |
| `p.enum(["a", "b"])` | `{"type": "string", "enum": [...]}` | `widget: "select"` |
| `p.color()` | `{"type": "string", "pattern": "^#(?:[0-9a-fA-F]{6}\|[0-9a-fA-F]{8})$"}` | `widget: "color"`, `animatable: true` |
| `p.font()` | `{"type": "string", "minLength": 1}`, the [font grammar](#nodes) | `widget: "font"` |
| `p.asset(kind?)` | `{"type": "string", "minLength": 1}`; kind `image`, `video` or `audio` | `widget: "asset"`, `asset: kind` |
| `p.angle()` | `{"type": "number"}`, degrees clockwise | `widget: "angle"`, `animatable: true` |
| `p.object({ … })` | `properties`, `required`, `additionalProperties: false` | `widget: "group"`, `order: [keys]` |
| `p.array(item)` | `{"type": "array", "items": …}` | `widget: "list"` |

Modifiers return a new schema: `.default(v)`, `.optional()`, `.label(text)` (`title`), `.describe(text)` (`description`), and on numbers and angles `.min(n)`, `.max(n)` (`minimum`, `maximum`) and `.step(n)` (`x-cutweave-ui.step`). A prop is required unless it is optional or has a default. A default that does not fit (`p.color().default("red")`) throws. `order` keeps the authored order, since a JSON object's key order is not kept by every reader. `animatable` marks the props the inspector offers keyframes for. TypeScript infers the props type from the builder (`InferProps<typeof schema>`).

`describe(def).props` of the example:

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "type": "object",
  "properties": {
    "name": { "type": "string", "x-cutweave-ui": { "widget": "text" } },
    "title": { "type": "string", "x-cutweave-ui": { "widget": "text" } },
    "accent": {
      "type": "string",
      "pattern": "^#(?:[0-9a-fA-F]{6}|[0-9a-fA-F]{8})$",
      "default": "#7c5cff",
      "x-cutweave-ui": { "widget": "color", "animatable": true }
    }
  },
  "required": ["name", "title"],
  "additionalProperties": false,
  "x-cutweave-ui": { "widget": "group", "order": ["name", "title", "accent"] }
}
```

## Motion helpers

**`interpolate(value, input, output, options)`**: `input` increases strictly and has the length of `output` (at least 2), or it throws. In the segment `input[i] ≤ value ≤ input[i+1]`, `t = (value − input[i]) / (input[i+1] − input[i])`, eased by `options.easing`, and the result is `(1 − t)·output[i] + t·output[i+1]` (exact at both ends). Outside the stops it holds the end value (`clamp: true`, the default) or continues the first or last segment in a straight line, without easing (`clamp: false`).

**`spring({ frame, fps, from = 0, to = 1, stiffness = 120, damping = 14, mass = 1 })`**: a mass `m` on a spring `k` with damping `c`, released at rest on frame 0: `x(t)` solves `m·x″ + c·x′ + k·(x − 1) = 0` with `x(0) = 0`, `x′(0) = 0`, at `t = frame / fps` seconds, and the result is `(1 − x)·from + x·to`. With `ω₀ = √(k/m)` and `ζ = c / (2√(km))`:

- `ζ < 1`: `x = 1 − e^(−ζω₀t)·(cos ω_d t + (ζω₀/ω_d)·sin ω_d t)`, `ω_d = ω₀√(1 − ζ²)`;
- `ζ = 1`: `x = 1 − (1 + ω₀t)·e^(−ω₀t)`;
- `ζ > 1`: `x = 1 + (r₂e^(r₁t) − r₁e^(r₂t)) / (r₁ − r₂)`, `r₁,₂ = −ζω₀ ± ω₀√(ζ² − 1)`.

Before frame 0 it is `from`. Closed form means any frame costs the same, in any order, and the motion is the same at any frame rate. The defaults (ζ ≈ 0.64) settle in about 0.6 s with a 7 % overshoot. A frame rate, stiffness or mass that is not positive, or negative damping, throws.

**`Easing`**: every curve clamps its input to 0..1 and returns exactly 0 at 0 and 1 at 1.

| Curve | Definition |
|---|---|
| `linear` | `t` |
| `ease`, `easeIn`, `easeOut`, `easeInOut` | The CSS keywords: `cubicBezier(0.25, 0.1, 0.25, 1)`, `(0.42, 0, 1, 1)`, `(0, 0, 0.58, 1)`, `(0.42, 0, 0.58, 1)` |
| `cubicBezier(x1, y1, x2, y2)` | CSS `cubic-bezier`: x1 and x2 within 0..1 (or it throws), solved to 10⁻¹⁴ in x |
| `backIn` | `2.70158·t³ − 1.70158·t²` |
| `elasticIn` | `−2^(10t − 10)·sin((10t − 10.75)·2π/3)` |
| `bounceOut` | Four parabolas: `7.5625·t²` below `1/2.75`, then `+ 0.75`, `+ 0.9375`, `+ 0.984375` around `1.5`, `2.25`, `2.625` (÷ 2.75) |
| `xOut`, `xInOut` | `xOut(t) = 1 − xIn(1 − t)`; `xInOut(t) = xIn(2t)/2` below ½, else `1 − xIn(2 − 2t)/2` (`bounceIn` is defined from `bounceOut` the same way) |

The in-out variants follow that one rule rather than separate constants per family.

**Reference tables.** [`fixtures/math.json`](../../packages/compose-runtime/fixtures/math.json) holds values for every curve, six custom Bézier curves, seven `interpolate` cases and seven springs (under-, critically and over-damped, undamped, heavy, at 24 to 60 fps). [`gen_math_fixtures.py`](../../packages/compose-runtime/fixtures/gen_math_fixtures.py) writes them from these definitions independently of the TypeScript (Bézier curves by bisection in Bernstein form; every spring value checked against a Runge-Kutta integration to 10⁻⁹), and the tests require agreement to 10⁻⁹.

## Random

`ctx.random(seed)` is stateless: the same `(item seed, seed)` always gives the same number. The algorithm:

1. **Bytes**: the item's seed (an unsigned 32-bit integer from the host) as 4 bytes little-endian; then, for a number seed, the byte `0x00` and its IEEE 754 binary64 bits as 8 bytes little-endian (−0 as +0); for a string seed, the byte `0x01` and its UTF-16 code units as 2 bytes little-endian each.
2. **Key**: 32-bit **FNV-1a** of those bytes (offset basis `0x811C9DC5`, prime `0x01000193`).
3. **Value**: the first output of **mulberry32** seeded with the key, divided by 2³²: `t = key + 0x6D2B79F5; t = imul(t ^ t >>> 15, t | 1); t ^= t + imul(t ^ t >>> 7, t | 61); (t ^ t >>> 14) >>> 0`, all mod 2³².

A seed that is `NaN` or infinite throws a `RangeError`, any other type a `TypeError`. The reference tables pin 72 values exactly (4 item seeds × 18 seeds, numbers and strings).

**Determinism.** Compositions never read a clock or an unseeded random number: the package's Biome configuration denies the `Date` and `performance` globals and has a rule against `Math.random`, and a test scans the sources and the minified bundle for them. The sandbox (WP-3B.03) removes them for composition code too.

## Nodes

`schema/scene-graph.json` is the contract with the renderer (WP-3B.04), generated from [`src/scene-defs.ts`](../../packages/compose-runtime/src/scene-defs.ts), the same definitions the components' types come from. A frame is `{ "version": 1, "nodes": [...] }`; each node is a JSON object with a `type`. Absent properties take the defaults below. Coordinates are scene pixels (the units of `ctx.size`), +y down; angles are degrees clockwise.

Every node: `x`, `y` (0), `rotation` (0), `scale` (1, a number or `{x, y}`), `opacity` (1; clamped to 0..1; a container fades its children as one layer), `blend` (`normal`; also `multiply`, `screen`, `overlay`, `darken`, `lighten`, `add`, `soft_light`, the engine's modes).

Nodes with a box of their own (`Rect`, `Ellipse`, `Text`, `Image`, `Video`) also take `anchor` (`{x: 0, y: 0}`): the point of the box, in box units, that `x`, `y` place and that rotation and scale turn around (`{x: 0.5, y: 0.5}` is the centre). Containers and paths turn around their local origin.

| Node (`type`) | Props (default) |
|---|---|
| `Group` (`group`) | `clip` (none): `{x, y, w, h, radius}` clips the children; children. |
| `Rect` (`rect`) | `w`, `h` (required); `radius` (0); `fill` (`"#ffffff"`), `stroke` (`"none"`), `strokeWidth` (1). Box (0, 0) to (w, h). |
| `Ellipse` (`ellipse`) | `w`, `h` (required); `fill`, `stroke`, `strokeWidth` as `Rect`. |
| `Path` (`path`) | `d` (required, SVG path data in local coordinates); `fill`, `stroke`, `strokeWidth`; `dash` (`[]`, lengths), `dashOffset` (0), `cap` (`butt`, `round`, `square`), `join` (`miter`, `round`, `bevel`), `fillRule` (`nonzero`, `evenodd`). |
| `Text` (`text`) | The text is its children (strings and numbers, joined). `font` (`"Inter"`), `size` (48), `fill` (`"#ffffff"`), `align` (`left`, `center`, `right`, `justify`), `width` (none: no wrapping), `lineHeight` (1.2 × size), `letterSpacing` (0 em). Its box is `width` (or the longest line) wide, one line height per line tall, top at the top of the first line. |
| `Image` (`image`) | `asset` (required: an asset id the host resolves; project or pack assets only, no files); `w`, `h` (none: the picture's own size; one of them: keep the aspect ratio); `fit` (`contain`, `cover`, `fill`) when both are given. |
| `Video` (`video`) | As `Image`, plus `time` (required): the source time in seconds to show, usually `ctx.time`. |
| `EffectRef` (`effect`) | `effect` (required: a contribution reference such as `cutweave.fx.gaussian-blur@1`), `params` (`{}`, any JSON; the effect's own schema checks it); children. Until effects exist (Phase 4) the renderer draws the children unchanged and logs `effect.unavailable`. |
| `Mask` (`mask`) | `mask` (required: nodes in the mask node's space), `mode` (`alpha`, `luminance`), `invert` (false); children. |

**Font**: the family, then optionally a weight (1 to 1000, default 400) and `italic`, separated by spaces: `"Inter"`, `"Inter 700"`, `"Noto Sans JP 700 italic"`. Read from the end: a last word `italic`, then a last word that is a number, are taken off; the rest is the family.

**Paint** (`fill`, `stroke`): a colour `#rrggbb` or `#rrggbbaa`, `"none"`, `{kind: "linear", angle, stops}` (degrees clockwise from left to right) or `{kind: "radial", center: {x, y}, radius, stops}` (centre in box units, radius as a fraction of the box's larger side), with 2 to 16 `stops` `{at, color}`. Gradients cover the node's box (a path's: its bounds) and have the shape of a text item's gradient fill in the project model (`Fill`, WP-3A.01).

**Children**: arrays, fragments, `null`, `undefined` and booleans are flattened away, so `{cond && <Rect … />}` and `.map()` work. Text outside `<Text>`, or a node inside it, throws. Containers draw children in order (later on top).

The JS side does not check node props at run time (the types do at compile time); the host checks frames against the schema, so an unknown `type`, an unknown property (`colour`) or a malformed value is reported, not drawn.

## Host entry

`@cutweave/compose/host` is how the engine's runtime (WP-3B.03) drives a composition:

- **Load**: evaluate the module (TS/JSX transpiled with the automatic runtime, import source `@cutweave/compose`, production mode; the three modules provided by the host), take the default export, and call `describe(def)` → `{ id, duration, props }` (the props JSON Schema with `$schema`).
- **Each frame**: `renderFrame(def, { frame, fps, frames, size, props, seed })` → `{ version: 1, nodes }`. `frames` is the instance's length in whole frames (at least 1); `props` are the resolved values at this frame; `seed` is the item's unsigned 32-bit seed, derived from its id (default 0). `size` must be the same for preview and export, so both draw the same scene. A bad input throws a `RangeError`.
- **Props**: `renderFrame` fills defaults (also in nested objects and array items) but does not validate; the host validates props against the schema from `describe` first.
- **Errors**: everything the package throws is a `TypeError` or `RangeError` whose message starts with what failed (`interpolate(): input must increase`), for the runtime's diagnostics.

## Names we chose and why

`@cutweave/compose` takes ideas that are common to frame-based motion tools (a pure function of the frame, schema-typed props, sequencing) and none of Remotion's API surface, which is source-available, not open source (licence hygiene, ADR-0012, WBS P3 note 7).

| Ours | Remotion | Why ours is different |
|---|---|---|
| `defineComposition({ id, props, duration, render })`, a module's default export | `<Composition id component durationInFrames fps width height defaultProps schema />` registered in a root component | A plain value, not a component tree; no frame rate or size of its own (the sequence's are used). |
| `duration` in seconds | `durationInFrames` | Frames tie a template to one frame rate. The §12 example said `durationInFrames: 120`; it now says `duration: 4`. |
| `render(ctx)` with `ctx.frame`, `ctx.fps`, `ctx.size` | `useCurrentFrame()`, `useVideoConfig()` hooks | An argument, not hooks: no React, no hidden state. |
| `ctx.progress`, `ctx.time`, `ctx.duration` | none | Relative and time-based authoring work at any frame rate and instance length. |
| `p.string()`, `p.color()`, … | zod schemas (`z.object`), `zColor()` | Our own small builder that emits JSON Schema with `x-cutweave-ui`; no zod in QuickJS and no `z` alias (WBS P3 note 7). |
| `interpolate(v, input, output, { clamp, easing })`, clamped by default | `interpolate(…, { extrapolateLeft, extrapolateRight, easing })`, extending by default | One switch and a safe default. The word is generic (React Native, d3, Framer Motion) and §12 uses it. |
| `spring({ frame, fps, from, to, stiffness, damping, mass })`, defaults 120 / 14 / 1 | `spring({ frame, fps, config: { damping, mass, stiffness, overshootClamping }, durationInFrames, delay, reverse })` | Flat physical parameters, our own defaults, no duration stretching or delay (shift `frame`). "Spring" is generic (react-spring, Framer Motion, SwiftUI). |
| `Easing.easeInOut`, `Easing.backOut`, `Easing.cubicBezier(…)` | `Easing.inOut(Easing.ease)`, `Easing.back(s)`, `Easing.bezier(…)` (from React Native) | Flat named curves with CSS names (`ease-in`, `cubic-bezier`) and the classic Penner families; no combinators. |
| `ctx.seq(from, duration, fn)`, `ctx.series([{ duration, render }])` | `<Sequence from durationInFrames>`, `<Series><Series.Sequence durationInFrames>` | Functions on the context, in seconds, returning nodes; not components. |
| `ctx.random(seed)` | `random(seed)` | Mixed with the item's seed, so two instances of one template differ; the algorithm is specified. |
| `Group`, `Rect`, `Ellipse`, `Path`, `Text`, `Image`, `Video`, `EffectRef`, `Mask` | DOM elements with CSS, `<AbsoluteFill>`, `<Img>`, `<Video src>`, `<OffthreadVideo>` | Scene-graph nodes drawn by our renderer; no DOM or CSS. `Video` takes an asset id and a source time. |
| `asset` ids resolved by the host | `staticFile()`, URLs | A composition cannot read files or the network. |

## Suggestions (not in v1)

Ideas outside the WP-3B.02 scope, for the owner to accept, defer or drop:

1. **`measureText(font, size, text)`** as a pure host function, so a background can fit its text (S4b finding 18). Today `anchor` and `align` cover centring, not fitting.
2. **Text styles on `Text`**: strokes, shadows, glow and a background box, as on text items (`TextStyle`, WP-3A.01). 3C.01 adds `animators[]`.
3. **`Path` `trim: [start, end]`** for draw-on effects (Outline Draw Title, Scribble Underline): `dash` needs the path length, which a composition cannot measure.
4. **Colour interpolation** (`mixColor(a, b, t)` or colours in `interpolate`).
5. **More easing**: the quad, cubic, quart, sine, expo and circ families, and `back`/`elastic` with parameters.
6. **`spring` initial velocity**, for chaining motions.
7. **More `p` modifiers**: `.multiline()` strings, integers, array length bounds, labels for enum values, and a way to keep a number out of keyframing.
8. **Gradient helpers** (`linear(angle, ...stops)`).
9. **Smooth noise** (`ctx.noise(seed, t)`) for wiggle and drift.
10. **Static-subtree hints** for the scene cache (WP-3B.03), if profiles show the need.

## Working on the package

| Task | Command |
|---|---|
| Tests (fixtures, schema, example, bundle budget) | `pnpm --filter @cutweave/compose test` |
| Types (runtime under ES2023 only, then tests) | `pnpm --filter @cutweave/compose typecheck` |
| Regenerate `schema/scene-graph.json` | `pnpm --filter @cutweave/compose gen:schema` |
| Bundle sizes (`--write` keeps `dist/bundle/`) | `pnpm --filter @cutweave/compose bundle` |
| Regenerate the reference tables | `python packages/compose-runtime/fixtures/gen_math_fixtures.py` (`--check` compares) |

The bundle (the three entry points, minified with Rolldown and Oxc) must stay within 30,000 bytes; v1 is about 10 KB.
