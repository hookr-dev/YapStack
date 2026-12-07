// Writes dictation-slots.json from the desktop's defaults. Not part of any test run:
// see README.md in this folder for the command.
import { createHash } from "node:crypto";
import { writeFileSync } from "node:fs";
import { it } from "vitest";
import { DEFAULT_DICTATION_SLOTS } from "@/stores/appStore";

it("exports the default dictation slots", () => {
  const out = process.env.YAPSTACK_SLOT_FIXTURE;
  if (!out) throw new Error("Set YAPSTACK_SLOT_FIXTURE to the fixture's path.");
  const slots = DEFAULT_DICTATION_SLOTS.map(({ prompt, ...slot }) => ({
    ...slot,
    promptSHA256: createHash("sha256").update(prompt, "utf8").digest("hex"),
  }));
  writeFileSync(out, JSON.stringify({ slots }, null, 2) + "\n");
  if (process.env.YAPSTACK_SLOT_PROMPTS) {
    writeFileSync(process.env.YAPSTACK_SLOT_PROMPTS, JSON.stringify(DEFAULT_DICTATION_SLOTS, null, 2));
  }
});
