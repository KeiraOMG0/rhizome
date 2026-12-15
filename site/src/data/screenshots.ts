// Every screenshot the site shows (public/img/), used by /screenshots and the teaser on /features.
// Phone screenshots: img/NAME.png (full size, 540x1088) with NAME-270.webp and NAME-540.webp.
// The desktop screenshot: img/desktop-overview.png (1216x839) with -608.webp and -1216.webp.
// `alt` says what the screen shows; `caption` is the short name, `note` the longer caption on
// /screenshots.

export interface PhoneShot {
  name: string;
  caption: string;
  note: string;
  alt: string;
}

export const PHONE_SHOTS: PhoneShot[] = [
  {
    name: "home",
    caption: "Home",
    note: "The first screen: whether the daemon is reachable, versions, the root provider, the device and what this session may do.",
    alt: "Manager home screen: connected, with manager and daemon version, root provider KernelSU, Pixel 8 Pro, Android 16, SELinux enforcing, and a capabilities summary.",
  },
  {
    name: "device",
    caption: "Device overview",
    note: "Diagnostics on one screen: CPU, memory, power, GPU, the busiest processes and the security state.",
    alt: "Device overview: per-core CPU bars, memory, power, GPU, busiest processes and a security panel with SELinux, verified boot, bootloader and patch levels.",
  },
  {
    name: "performance",
    caption: "Performance and Perfetto",
    note: "A live view that refreshes every two seconds, and a button to record a Perfetto system trace.",
    alt: "Performance tab: live refresh every two seconds, a Record a Perfetto trace panel, and per-core CPU usage with frequencies and governor.",
  },
  {
    name: "files",
    caption: "File browser",
    note: "The device's file system with mode, owner, modification time and SELinux context for each entry.",
    alt: "File browser at the root directory, each entry with mode, owner, modification time and SELinux context.",
  },
  {
    name: "more",
    caption: "Feature menu",
    note: "Everything else the manager covers, from processes and logs to backups and the terminal.",
    alt: "More menu listing processes, modules, logs, capabilities, app access, advanced mode, store, boot and rescue, backup and restore, and terminal.",
  },
  {
    name: "rescue",
    caption: "Boot and rescue",
    note: "The kill switch, the reboot guard and the installed root modules, with buttons to disable them and undo.",
    alt: "Boot and rescue screen: kill switch off, reboot guard, installed root modules, and buttons to disable modules, undo the last rescue and turn on the kill switch.",
  },
];

export const DESKTOP_SHOT = {
  caption: "Rhizome Desktop: the Overview screen",
  note: "The same data as rhizome device info, in a window. Taken against the Android emulator.",
  alt: "Rhizome Desktop window: a sidebar with device, manage and system sections, and the Overview page showing device, root and daemon facts and the capabilities granted to the computer's session.",
};

/** srcset for a phone screenshot, relative to the page's root prefix ("" or "../"). */
export const phoneSrcset = (name: string, root = "") =>
  `${root}img/${name}-270.webp 270w, ${root}img/${name}-540.webp 540w`;
