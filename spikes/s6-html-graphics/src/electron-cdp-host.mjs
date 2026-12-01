// SPDX-License-Identifier: GPL-3.0-or-later
// Experiment: can one CDP driver serve both binaries? This Electron main only opens one
// offscreen, transparent, sandboxed window in an in-memory session and waits; everything else
// (request interception, the frame runtime, capture) is done by src/render-chrome.mjs over
// --remote-debugging-pipe, exactly as with chrome-headless-shell (--binary electron).
import { BrowserWindow, app, session } from "electron";

const argv = process.argv;
const scale = Number(argv[argv.indexOf("--scale") + 1] || 1);
if (argv.includes("--no-gpu")) app.disableHardwareAcceleration();
app.on("window-all-closed", () => {});

app.whenReady().then(() => {
  const ses = session.fromPartition(`s6-cdp-${process.pid}`, { cache: false });
  ses.setPermissionRequestHandler((_wc, _p, cb) => cb(false));
  ses.setPermissionCheckHandler(() => false);
  ses.on("will-download", (e) => e.preventDefault());
  const win = new BrowserWindow({
    show: false,
    width: 1920 * scale,
    height: 1080 * scale,
    useContentSize: true,
    frame: false,
    transparent: true,
    backgroundColor: "#00000000",
    enableLargerThanScreen: true,
    webPreferences: {
      offscreen: true,
      session: ses,
      sandbox: true,
      contextIsolation: true,
      nodeIntegration: false,
      disableDialogs: true,
      backgroundThrottling: false,
      zoomFactor: scale,
    },
  });
  win.setContentSize(1920 * scale, 1080 * scale); // the constructor clamps to the screen work area
  win.webContents.setWebRTCIPHandlingPolicy("disable_non_proxied_udp");
  win.webContents.setWindowOpenHandler(() => ({ action: "deny" }));
  win.webContents.setFrameRate(240);
  win.loadURL("about:blank");
});
