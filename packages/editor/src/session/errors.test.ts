// SPDX-License-Identifier: GPL-3.0-or-later
// A refused project action in the person's words (#400, #401): the reason code of an `invalid`
// (ADR-0052) chooses the text, never the engine's message, so a reworded message changes
// nothing here and a lock on another computer has words of its own.
import { RpcError } from "@cutweave/protocol";
import { describe, expect, it } from "vitest";
import { createI18n } from "../i18n/index.ts";
import { describeProjectError } from "./errors.ts";

const t = (key: string, vars?: Readonly<Record<string, string | number>>) =>
  vars === undefined ? key : `${key} ${JSON.stringify(vars)}`;
// What an `invalid` from `project.open` carries on the wire: the message is not read.
const refused = (reason: string, message = "reworded by the engine") =>
  describeProjectError(
    new RpcError("invalid", message, "/path", { code: "invalid", reason }),
    t as never,
  );

describe("describeProjectError", () => {
  it("words every code of the project family (crates/cutweave-commands/src/error.rs)", () => {
    expect(refused("project.locked")).toBe("projectUi.reason.locked");
    expect(refused("project.locked_elsewhere")).toBe("projectUi.reason.lockedElsewhere");
    expect(refused("project.not_found")).toBe("projectUi.reason.missing");
    expect(refused("project.ambiguous")).toBe("projectUi.reason.ambiguous");
    expect(refused("project.exists")).toBe("projectUi.reason.exists");
  });

  it("says a lock on another computer without a process, a computer or a time (#400)", () => {
    const engineSaid =
      "invalid value at `/path`: the project has a lock from another computer, which cannot " +
      "be checked from here";
    const i18n = createI18n("en");
    const said = describeProjectError(
      new RpcError("invalid", engineSaid, "/path", {
        code: "invalid",
        reason: "project.locked_elsewhere",
        quoted: [{ what: "name", text: "OFFICE-PC" }],
      }),
      i18n.t.bind(i18n) as never,
    );
    expect(said).toBe(
      "It is open on another computer, or was not closed there. Close it on that computer, " +
        "then try again.",
    );
    expect(said).not.toMatch(/OFFICE-PC|pid|unix|engine said|take over/i);
    expect(said).not.toBe(i18n.t("projectUi.reason.locked"));
  });

  it("does not read meaning out of the message of a refusal with no reason", () => {
    // The old wordings alone are no longer recognized: the engine's text is said as it is.
    for (const message of [
      "the project is already open in another Cutweave process",
      "no .cutweave project document found there",
      "a project already exists there",
    ]) {
      expect(describeProjectError(new RpcError("invalid", message, "/path"), t as never)).toBe(
        `projectUi.reason.other ${JSON.stringify({ message })}`,
      );
    }
    expect(refused("project.something_new", "m")).toBe(
      `projectUi.reason.other ${JSON.stringify({ message: "m" })}`,
    );
    expect(refused("toString", "m")).toBe(
      `projectUi.reason.other ${JSON.stringify({ message: "m" })}`,
    );
  });

  it("tells a read-only refusal apart by its wording, the one the codes do not cover", () => {
    // `unsupported` carries no reason code (ADR-0052 covers `invalid` only; #401).
    const readOnly = new RpcError(
      "unsupported",
      "unsupported: the project is open read-only (opened read-only on request); save a copy " +
        "with project.save_as",
    );
    expect(describeProjectError(readOnly, t as never)).toBe("projectUi.reason.readOnly");
  });
});
