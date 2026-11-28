//! Runtime fact gathering on the device. Structured sources only:
//! * properties via bionic `__system_property_find` + `__system_property_read_callback`
//!   (no `getprop` parsing; the callback form has no 92-byte value limit),
//! * SELinux mode from selinuxfs `/sys/fs/selinux/enforce`,
//! * own SELinux context from `/proc/self/attr/current`,
//! * kernel release from `uname(2)`.

use std::fs;
use std::path::Path;

use rhizome_core::capability::{Capability, CapabilitySet};
use rhizome_core::session::DeviceFacts;
use rhizome_protocol::v1::{self, SelinuxMode};

use crate::provider::{self, Detection, Evidence};

#[cfg(target_os = "android")]
mod props {
    use std::ffi::{c_char, c_void, CStr, CString};

    #[repr(C)]
    pub struct PropInfo {
        _private: [u8; 0],
    }

    extern "C" {
        fn __system_property_find(name: *const c_char) -> *const PropInfo;
        fn __system_property_read_callback(
            pi: *const PropInfo,
            callback: extern "C" fn(cookie: *mut c_void, name: *const c_char, value: *const c_char, serial: u32),
            cookie: *mut c_void,
        );
    }

    extern "C" fn on_value(cookie: *mut c_void, _name: *const c_char, value: *const c_char, _serial: u32) {
        // SAFETY: cookie is the &mut Option<String> passed below; value is a valid C string
        // for the duration of the callback (bionic contract).
        unsafe {
            let out = &mut *(cookie as *mut Option<String>);
            *out = Some(CStr::from_ptr(value).to_string_lossy().into_owned());
        }
    }

    pub fn get(name: &str) -> Option<String> {
        let c = CString::new(name).ok()?;
        // SAFETY: c is a valid NUL-terminated string; the returned pointer is owned by bionic.
        let pi = unsafe { __system_property_find(c.as_ptr()) };
        if pi.is_null() {
            return None;
        }
        let mut out: Option<String> = None;
        // SAFETY: pi is non-null and from __system_property_find; cookie outlives the call.
        unsafe { __system_property_read_callback(pi, on_value, &mut out as *mut _ as *mut c_void) };
        out
    }
}

#[cfg(not(target_os = "android"))]
mod props {
    pub fn get(_name: &str) -> Option<String> {
        None
    }
}

pub fn prop(name: &str) -> String {
    props::get(name).unwrap_or_default()
}

fn read_trimmed(p: &str) -> Option<String> {
    fs::read(p).ok().map(|b| String::from_utf8_lossy(&b).trim_end_matches(['\0', '\n', '\r']).trim().to_string())
}

pub fn selinux_mode() -> SelinuxMode {
    match read_trimmed("/sys/fs/selinux/enforce").as_deref() {
        Some("1") => SelinuxMode::Enforcing,
        Some("0") => SelinuxMode::Permissive,
        Some(_) => SelinuxMode::Unspecified,
        None if !Path::new("/sys/fs/selinux").exists() => SelinuxMode::Disabled,
        None => SelinuxMode::Unspecified,
    }
}

pub fn own_selinux_context() -> Option<String> {
    read_trimmed("/proc/self/attr/current").filter(|s| !s.is_empty())
}

pub fn kernel_release() -> String {
    // SAFETY: utsname is plain data; uname fills it or returns -1.
    unsafe {
        let mut u: libc::utsname = std::mem::zeroed();
        if libc::uname(&mut u) != 0 {
            return String::new();
        }
        std::ffi::CStr::from_ptr(u.release.as_ptr()).to_string_lossy().into_owned()
    }
}

pub fn gather_evidence() -> Evidence {
    // SAFETY: geteuid cannot fail.
    let euid = unsafe { libc::geteuid() };
    let own_domain = own_selinux_context().and_then(|c| rhizome_core::peer::selinux_domain(&c).map(String::from));
    let is_file = |p: &str| fs::metadata(p).map(|m| m.is_file()).unwrap_or(false);
    let is_dir = |p: &str| fs::metadata(p).map(|m| m.is_dir()).unwrap_or(false);
    let var = |k: &str| std::env::var(k).ok();
    let var_pair = |v: &str, c: &str| match (var(v), var(c)) {
        (None, None) => None,
        (v, c) => Some((v.unwrap_or_default(), c.unwrap_or_default())),
    };
    let magisk_version = fs::read("/data/adb/magisk/util_functions.sh")
        .ok()
        .and_then(|b| provider::parse_magisk_util_functions(&String::from_utf8_lossy(&b)));
    Evidence {
        euid,
        own_domain,
        ksud_present: is_file("/data/adb/ksud"),
        magisk_dir_present: is_dir("/data/adb/magisk"),
        // Magisk's tmpfs: /debug_ramdisk on Android 11+, /sbin before (Magisk docs/guides.md).
        magisk_tmp_present: is_file("/debug_ramdisk/magisk") || is_file("/sbin/magisk"),
        apd_present: is_file("/data/adb/apd"),
        ap_dir_present: is_dir("/data/adb/ap"),
        env: provider::EnvProvider::from_vars(var("KSU").as_deref(), var("APATCH").as_deref()),
        versions: provider::Versions {
            ksu: var_pair("KSU_VER", "KSU_VER_CODE"),
            magisk: magisk_version,
            apatch: var_pair("APATCH_VER", "APATCH_VER_CODE"),
        },
    }
}

/// Everything the daemon reports, gathered once at startup.
pub struct Snapshot {
    pub facts: DeviceFacts,
    pub info: v1::DeviceInfo,
    pub detected: CapabilitySet,
    pub detection: Detection,
    pub evidence: Evidence,
}

pub fn snapshot() -> Snapshot {
    let evidence = gather_evidence();
    let detection = provider::decide(&evidence);
    let api: u32 = prop("ro.build.version.sdk").parse().unwrap_or(0);
    let info = v1::DeviceInfo {
        manufacturer: prop("ro.product.manufacturer"),
        model: prop("ro.product.model"),
        device: prop("ro.product.device"),
        android_release: prop("ro.build.version.release"),
        android_api: api,
        architecture: prop("ro.product.cpu.abi"),
        build_fingerprint: prop("ro.build.fingerprint"),
        security_patch: prop("ro.build.version.security_patch"),
        kernel_release: kernel_release(),
    };
    let facts = DeviceFacts {
        android_api: api,
        android_release: info.android_release.clone(),
        model: info.model.clone(),
        architecture: info.architecture.clone(),
        root: evidence.euid == 0,
        root_provider: detection.provider,
        // From the module-script environment / Magisk's util_functions.sh; see docs/PROVIDERS.md.
        root_provider_variant: detection.variant.clone(),
        selinux: selinux_mode(),
        verified_boot: prop("ro.boot.verifiedbootstate"),
    };
    // Advertise only what this build implements AND what works right now.
    let mut detected = CapabilitySet::new();
    if !info.model.is_empty() && api > 0 {
        detected.insert(Capability::DeviceRead);
    }
    Snapshot { facts, info, detected, detection, evidence }
}
