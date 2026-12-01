// SPDX-License-Identifier: GPL-3.0-or-later
// Keeps every browser Puppeteer-based tools download (the HyperFrames CLI included) inside the
// spike's git-ignored .bin folder instead of ~/.cache/puppeteer, and stops install-time downloads.
const { join } = require("node:path");

module.exports = {
  cacheDirectory: join(__dirname, ".bin", "puppeteer"),
  skipDownload: true,
};
