package dev.rhizome.client;

/** Human descriptions of capability names (docs/CAPABILITIES.md), for prompts and lists. */
public final class Capabilities {
    private Capabilities() {}

    public static String describe(String cap) {
        switch (cap) {
            case "device.read": return "Read device information (model, Android version, kernel)";
            case "packages.read": return "List installed apps";
            case "packages.manage": return "Install, remove, enable and disable apps";
            case "files.read": return "Read any file on the device";
            case "files.write": return "Write any file on the device";
            case "process.read": return "List running processes";
            case "process.control": return "Stop and signal processes";
            case "system.control": return "Change system settings, reboot";
            case "performance": return "Read performance data";
            case "network": return "Inspect and change networking";
            case "kernel.interface": return "Use kernel and root-provider interfaces";
            case "grants.manage": return "Manage which apps may use Rhizome and answer their requests";
            case "logs.read": return "Read Rhizome's own logs";
            case "shizuku": return "Serve apps built on the Shizuku API (shell or root, approved per app)";
            case "terminal": return "Open a shell as uid 2000 (adb shell user) on the device";
            case "terminal.root": return "Open a root shell on the device (full control)";
            case "boot.read": return "Read the boot timeline, boot reasons, earlier boots' Rhizome logs and rescue state";
            case "rescue": return "Disable all Rhizome or root modules and switch the Rhizome daemon off";
            case "backup": return "Back up and restore apps with all their data";
            case "settings.advanced": return "Turn on dangerous daemon settings (the terminal, protected file writes)";
            default: return cap;
        }
    }

    /** Capabilities that can change device state (shown with a warning). */
    public static boolean isDangerous(String cap) {
        switch (cap) {
            case "packages.manage":
            case "files.write":
            case "process.control":
            case "system.control":
            case "kernel.interface":
            case "grants.manage":
            case "shizuku":
            case "terminal":
            case "terminal.root":
            case "rescue":
            case "backup":
            case "settings.advanced":
                return true;
            default:
                return false;
        }
    }
}
