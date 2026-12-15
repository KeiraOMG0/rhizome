// Test-status tiers ("how far is this tested"). The values come from README.md "## What works"
// (parsed in src/lib/readme.ts): ✅ device, 🧪 emu, 🚧 wip. Always shown as words, never colour alone.
// STATUS_LABELS is the only wording for a tier anywhere on the site: the maturity table and its
// key, the feature cards, the provider table, the trust strip and FAQ answers that name a tier.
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
  wip: "the code exists but has not been tried, or cannot be used yet",
};
