// Test-status kinds ("how far is this tested"). The values come from README.md "## What works"
// (parsed in src/lib/readme.ts): ✅ device, 🧪 emu, 🚧 wip. Always shown as words, never colour alone.
export type StatusKind = "device" | "emu" | "wip";

/** Full wording (default label of <Status>). */
export const STATUS_LABELS: Record<StatusKind, string> = {
  device: "verified on a real phone",
  emu: "verified on the emulator",
  wip: "built, not yet usable or tested",
};

/** Short wording for the maturity table's Status column. Some README rows are computer-side
 *  (CLI platforms, installers, release builds), so the words cover both. */
export const STATUS_SHORT: Record<StatusKind, string> = {
  device: "Real device",
  emu: "Emulator / CI",
  wip: "Built, untested",
};

/** What each short word means (the key above the maturity table). */
export const STATUS_KEY: Record<StatusKind, string> = {
  device: "verified on a real phone, or on a real computer for the computer-side rows",
  emu: "verified on the Android emulator, or in CI and WSL for the computer-side rows; not yet on a real phone",
  wip: "built, but not usable or tested yet",
};

/** The one status line on a feature card (it links to the maturity table). */
export const STATUS_CARD: Record<StatusKind, string> = {
  device: "Tested on a real phone",
  emu: "Tested on the emulator",
  wip: "Built, not usable yet",
};
