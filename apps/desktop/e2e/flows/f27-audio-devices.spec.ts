// SPDX-License-Identifier: GPL-3.0-or-later
// F27 Audio devices and the loudness target (docs/user-flows.md; WP-2E.08), as a person does it:
// File > Settings… > Audio lists the outputs this computer has (the null device in the flows: the
// engine runs on the null clock, so there is one), choose it and go back to the system default
// (the engine reports the output it plays on each time); give the voiceover count-in 1 s, the
// output buffer 512 samples and the recording latency 20 ms; set the loudness target to −16 LUFS
// and Normalize a clip with the Inspector's "My target", which must leave the clip at
// −16 LUFS (its measured loudness plus the gain it was given). Quit and relaunch on the same
// profile: the page shows every choice again, and the new engine has been sent the devices.
//
// What this cannot show on a CI machine: a second real output to move the sound to while a
// project plays (the null host has one device; the switch itself, its gap and the audio clock
// across it are measured on a mock host in `cutweave-audio`'s `output::tests`), and the toast
// "Audio moved to <device>" (the engine sends `audio.output_moved` only when a device goes away).
//
// Needs the engine built with FFmpeg and the fetched corpus (`just corpus`): measuring a clip's
// loudness decodes real sound, like F17 and F75. Without either the flow skips and says why.
import type { Page } from "@playwright/test";
import { editorCall, expect, test } from "../fixtures.ts";
import { copyCorpusClips, corpusDir } from "./export-helpers.ts";
import {
  clickClip,
  closeSettings,
  createProject,
  dirtyDot,
  dropCard,
  editorCaughtUp,
  hasRealEngine,
  item,
  launchFlowApp,
  mediaCards,
  openSettingsPage,
  pickFiles,
  profileDir,
  removeDir,
  sequence,
  shortcut,
  snapshot,
  workspace,
} from "./helpers.ts";
import { chooseOption, expectSelected, openSelect, selectTrigger } from "./select.ts";

const BOUND = { timeout: 30_000 };

/** A corpus sound at about -21 LUFS, a few seconds long: it measures in a moment. */
const CLIP = "audio_48000.wav";

/** What `audio.list_devices` and `audio.set_devices` answer (the parts this flow reads). */
interface Devices {
  outputs: { id: string; name: string; default: boolean }[];
  output_in_use: string | null;
}
interface InForce {
  output: string | null;
  input: string;
  buffer: number;
  latency_ms: number;
}

const listDevices = (page: Page): Promise<Devices> =>
  editorCall<Devices>(page, "audio.list_devices", {});
/** The devices in force: `audio.set_devices` with nothing to change reports them. */
const inForce = (page: Page): Promise<InForce> =>
  editorCall<InForce>(page, "audio.set_devices", {});

const OUTPUT = "Output device";
const TARGET = "Loudness target";

test.describe("F27 audio devices and the loudness target", () => {
  test.skip(!hasRealEngine, "cutweave-engine-serve is not built");

  test("pick an output and go back, set the count-in, buffer, latency and loudness target, Normalize, relaunch", async () => {
    test.setTimeout(300_000);
    const info = test.info();
    const corpus = corpusDir();
    test.skip(corpus === null, "the corpus is not fetched (just corpus)");
    const work = workspace();
    const home = profileDir();
    try {
      const first = await launchFlowApp(work, home, { realMedia: true });
      try {
        const { app, page } = first;
        const caps = await editorCall<{ available?: boolean }>(page, "media.capabilities");
        test.skip(
          caps.available !== true,
          "this engine has no media backend; build it with --features cutweave-engine/ffmpeg",
        );

        // A saved project with a sound on A1.
        await createProject(app, page, "Audio devices", work.dir);
        await pickFiles(app, copyCorpusClips(corpus ?? "", work.media, [CLIP]));
        await page.getByRole("button", { name: "Import", exact: true }).click();
        await expect(mediaCards(page)).toHaveCount(1);
        await dropCard(page, CLIP, "A1", 0);
        await editorCaughtUp(page);
        const sound = (await sequence(page)).tracks.find((t) => t.name === "A1")?.items[0];
        if (sound === undefined) throw new Error("expected the sound on A1");

        // 1. Settings > Audio lists the outputs: the system default, and the machine's devices
        // (in the flows, the null output). The sound is on the null output now.
        const settings = await openSettingsPage(page, app, "Audio");
        await expect(selectTrigger(settings, OUTPUT)).toBeVisible();
        const trigger = await selectTrigger(settings, OUTPUT).boundingBox();
        const list = await openSelect(settings, OUTPUT);
        await expect(list.getByRole("menuitemradio")).toHaveText([
          "System default (Null output)",
          "Null output",
        ]);
        // The closed field is the page's usual width, so it ends this name in an ellipsis; the
        // open list is as wide as the name needs: its text is whole, and wider than the field.
        const longest = list.getByRole("menuitemradio", { name: "System default (Null output)" });
        const label = longest.locator(".cw-menu__label");
        await expect(label).toBeVisible();
        const clipped = await label.evaluate((el) => el.scrollWidth - el.clientWidth);
        expect(clipped).toBeLessThanOrEqual(0);
        const menu = await list.boundingBox();
        expect(menu?.width ?? 0).toBeGreaterThan(trigger?.width ?? Number.POSITIVE_INFINITY);
        await snapshot(page, info, "audio settings, output list open");
        await page.keyboard.press("Escape");
        await expect(list).toBeHidden();
        await expectSelected(settings, OUTPUT, "System default (Null output)");
        expect((await listDevices(page)).output_in_use).toBe("Null output");
        await snapshot(page, info, "audio settings");

        // 2. Choose another output, and back: each choice is what the engine plays on, and the
        // buffer and the latency it was sent stay as they are.
        await chooseOption(settings, OUTPUT, "Null output");
        await expect.poll(async () => (await inForce(page)).output, BOUND).toBe("Null output");
        await chooseOption(settings, OUTPUT, "System default (Null output)");
        await expect.poll(async () => (await inForce(page)).output, BOUND).toBe("Null output");

        // 3. The rest of This computer: the buffer and the recording latency reach the engine.
        await chooseOption(settings, "Output buffer", "512 samples");
        await expect.poll(async () => (await inForce(page)).buffer, BOUND).toBe(512);
        const latency = settings.getByRole("spinbutton", {
          name: "Recording latency compensation",
        });
        await latency.fill("20");
        await expect.poll(async () => (await inForce(page)).latency_ms, BOUND).toBe(20);

        // 4. Preferences: the count-in, and the loudness target at −16 LUFS.
        const countIn = settings.getByRole("radiogroup", { name: "Count-in before recording" });
        await expect(countIn.getByRole("radio", { name: "3 s" })).toHaveAttribute(
          "aria-checked",
          "true",
        );
        await countIn.getByRole("radio", { name: "1 s" }).click();
        await expect(countIn.getByRole("radio", { name: "1 s" })).toHaveAttribute(
          "aria-checked",
          "true",
        );
        await expectSelected(settings, TARGET, "−14 LUFS (social media, streaming)");
        await chooseOption(settings, TARGET, "−16 LUFS (podcast)");
        await snapshot(page, info, "audio settings chosen");
        await closeSettings(settings);

        // 5. Normalize the sound with the Inspector's "My target" button: it reads -16 LUFS (the
        // preset buttons beside it keep their own numbers).
        await clickClip(page, sound.id);
        const normalize = page.getByRole("group", { name: "Normalize loudness" });
        const mine = normalize.getByRole("button", { name: "My target, −16 LUFS" });
        await expect(mine).toBeVisible(BOUND);
        await snapshot(page, info, "the sound selected");
        await mine.click();
        await expect
          .poll(async () => (await item(page, sound.id)).audio.gain, { timeout: 120_000 })
          .not.toBe(0);
        await editorCaughtUp(page);
        const gain = (await item(page, sound.id)).audio.gain;
        const [measured] = (
          await editorCall<{ items: { integrated_lufs: number | null }[] }>(
            page,
            "audio.analyze_loudness",
            { item: sound.id },
          )
        ).items;
        expect(measured?.integrated_lufs).not.toBeNull();
        // The sound's loudness at unity plus the gain it was given is the target, to 0.5 LU.
        expect(Math.abs((measured?.integrated_lufs ?? 0) + gain - -16)).toBeLessThanOrEqual(0.5);
        await snapshot(page, info, "normalized to the target");

        // 6. Saved, then quit.
        await shortcut(app, "Control+S");
        await expect(dirtyDot(page)).toBeHidden(BOUND);
      } finally {
        await first.close();
      }

      // 7. Relaunched on the same profile: every choice is as it was left, and this engine has
      // been sent the devices (buffer and latency) after its handshake.
      const second = await launchFlowApp(work, home, { realMedia: true });
      try {
        const { app, page } = second;
        const settings = await openSettingsPage(page, app, "Audio");
        await expectSelected(settings, OUTPUT, "System default (Null output)");
        await expectSelected(settings, "Output buffer", "512 samples");
        await expect(
          settings.getByRole("spinbutton", { name: "Recording latency compensation" }),
        ).toHaveValue("20");
        await expect(
          settings
            .getByRole("radiogroup", { name: "Count-in before recording" })
            .getByRole("radio", { name: "1 s" }),
        ).toHaveAttribute("aria-checked", "true");
        await expectSelected(settings, TARGET, "−16 LUFS (podcast)");
        await expect
          .poll(async () => await inForce(page), BOUND)
          .toMatchObject({ buffer: 512, latency_ms: 20, output: "Null output" });
        await snapshot(page, info, "after the relaunch");
        await closeSettings(settings);
      } finally {
        await second.close();
      }
    } finally {
      removeDir(work.dir);
      removeDir(home);
    }
  });
});
