// Test-status tags ("how far is this tested"), shared by the feature cards and the legend.
export type StatusKind = "device" | "emu" | "wip";

export const STATUS_LABELS: Record<StatusKind, string> = {
  device: "verified on a real phone",
  emu: "verified on the emulator",
  wip: "built, not yet usable or tested",
};
