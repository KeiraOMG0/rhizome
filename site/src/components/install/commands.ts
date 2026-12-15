// The one-line installer commands, shared by the landing quick start and /install.
// macOS and Linux use the same install.sh; Windows uses install.ps1.

const RAW = "https://raw.githubusercontent.com/KeiraOMG0/rhizome/master";

/** Windows, PowerShell: the CLI only. */
export const PS_CLI = `irm ${RAW}/install.ps1 | iex`;

/** Windows, PowerShell, with options (pass e.g. "-Desktop"). */
export const psWith = (opts: string): string =>
  `& ([scriptblock]::Create((irm ${RAW}/install.ps1))) ${opts}`;

/** macOS and Linux, sh: the CLI only. */
export const SH_CLI = `curl -fsSL ${RAW}/install.sh | sh`;

/** macOS and Linux, sh, with options (pass e.g. "--desktop"). */
export const shWith = (opts: string): string => `curl -fsSL ${RAW}/install.sh | sh -s -- ${opts}`;
