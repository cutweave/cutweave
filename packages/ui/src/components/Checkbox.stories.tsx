// SPDX-License-Identifier: GPL-3.0-or-later
import { useState } from "react";
import { Checkbox } from "./Checkbox.tsx";

export default { title: "Inputs/Checkbox", component: Checkbox, tags: ["autodocs"] };

const col = {
  padding: "var(--space-4)",
  display: "flex",
  flexDirection: "column",
  gap: "var(--space-1)",
  width: "var(--layer-width-sm)",
} as const;

const GROUPS = ["Transform", "Crop", "Flip", "Compositing", "Audio"] as const;

/** Unticked, ticked, indeterminate and disabled, each with its label beside it. */
export const States = {
  render: () => {
    function Demo() {
      const [chosen, setChosen] = useState<ReadonlySet<string>>(new Set(["Transform", "Crop"]));
      const all =
        chosen.size === GROUPS.length ? true : chosen.size === 0 ? false : "indeterminate";
      const toggle = (name: string, on: boolean) => {
        const next = new Set(chosen);
        if (on) next.add(name);
        else next.delete(name);
        setChosen(next);
      };
      return (
        <div style={col}>
          <Checkbox
            label="All attributes"
            checked={all}
            onCheckedChange={(on) => setChosen(on ? new Set(GROUPS) : new Set())}
          />
          {GROUPS.map((name) => (
            <Checkbox
              key={name}
              label={name}
              checked={chosen.has(name)}
              onCheckedChange={(on) => toggle(name, on)}
            />
          ))}
          <Checkbox
            label="Captions (none on the clip)"
            checked={false}
            disabled
            onCheckedChange={() => {}}
          />
          <Checkbox label="Speed (locked)" checked disabled onCheckedChange={() => {}} />
        </div>
      );
    }
    return <Demo />;
  },
};

/** No visible text: the box is named by `aria-label` and keeps a `hit-min` target. */
export const Unlabelled = {
  render: () => {
    function Demo() {
      const [on, setOn] = useState(true);
      return (
        <div style={col}>
          <Checkbox aria-label="Duck A1 under voice" checked={on} onCheckedChange={setOn} />
        </div>
      );
    }
    return <Demo />;
  },
};
