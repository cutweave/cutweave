// SPDX-License-Identifier: MIT OR Apache-2.0
/**
 * `ctx.random(seed)`: a stateless, seeded random number (WP-3B.02). The value depends only on the
 * item's seed (from the host, derived from the item id) and on `seed`, never on the frame, the
 * call order or the machine. The algorithm, pinned by `fixtures/math.json`:
 *
 * 1. Bytes: the item seed as 4 bytes little-endian; then for a number `0x00` and its IEEE 754
 *    binary64 bits as 8 bytes little-endian (−0 as +0), for a string `0x01` and its UTF-16 code
 *    units as 2 bytes little-endian each.
 * 2. Key: FNV-1a (32-bit) of those bytes.
 * 3. Value: the first output of mulberry32 seeded with the key, divided by 2^32: in [0, 1).
 */

/** A random number in [0, 1) for a seed. */
export type RandomFunction = (seed: number | string) => number;

const scratch = new DataView(new ArrayBuffer(8));

/** One FNV-1a step: xor the byte in, multiply by the FNV prime (mod 2^32). */
const fnv = (hash: number, byte: number) => Math.imul(hash ^ byte, 0x01000193);

/** `ctx.random` for an item whose seed is `itemSeed` (an unsigned 32-bit integer). */
export function seededRandom(itemSeed: number): RandomFunction {
  let base = 0x811c9dc5;
  for (let i = 0; i < 32; i += 8) base = fnv(base, (itemSeed >>> i) & 0xff);
  return (seed) => {
    let h = base;
    if (typeof seed === "number") {
      if (!Number.isFinite(seed)) throw new RangeError("random(): a number seed must be finite");
      scratch.setFloat64(0, seed === 0 ? 0 : seed, true);
      h = fnv(h, 0);
      for (let i = 0; i < 8; i++) h = fnv(h, scratch.getUint8(i));
    } else if (typeof seed === "string") {
      h = fnv(h, 1);
      for (let i = 0; i < seed.length; i++) {
        const unit = seed.charCodeAt(i);
        h = fnv(fnv(h, unit & 0xff), unit >>> 8);
      }
    } else {
      throw new TypeError("random(): the seed is a number or a string");
    }
    let t = (h + 0x6d2b79f5) | 0;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
