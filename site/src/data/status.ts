// Test-status tiers ("how far is this tested"). The values come from README.md "## What works"
// (parsed in src/lib/readme.ts): ✅ device, 🧪 emu, 🚧 wip. Always shown as words, never colour alone.
// STATUS_LABELS is the wording for a tier on the site: the maturity table, the provider table, the
// trust strip and FAQ answers that name a tier. The feature cards use STATUS_CARD_LABELS and the
// key above the maturity table STATUS_KEY; both are defined here, nowhere else.
export type StatusKind = "device" | "emu" | "wip";

/** The one label per tier. Some README rows are computer-side (CLI platforms, installers, release
 *  builds), so the words cover both; STATUS_KEY says how. */
export const STATUS_LABELS: Record<StatusKind, string> = {
  device: "Verified on real hardware",
  emu: "Verified on the emulator or in CI",
  wip: "Built, untested",
};

/** What each label covers (the key above the maturity table); it explains, never relabels. */
export const STATUS_KEY: Record<StatusKind, string> = {
  device: "a real phone, or a real computer for the computer-side rows",
  emu: "the Android emulator, or CI and WSL for the computer-side rows; not yet on a real phone",
  wip: "not usable or tested yet",
};

/** The feature cards' status line: the same tiers, but a card says what it means for using it.
 *  Only "wip" differs from STATUS_LABELS. */
export const STATUS_CARD_LABELS: Record<StatusKind, string> = {
  ...STATUS_LABELS,
  wip: "Built, not usable yet",
};
