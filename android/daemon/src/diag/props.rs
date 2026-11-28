//! The `props` source: system properties read through bionic (no `getprop` parsing), for the
//! `properties` topic and most of `security`.
//!
//! Properties come from `__system_property_foreach` + `__system_property_read_callback` (the
//! callback form has no 92-byte value limit). Off Android there are no system properties and
//! the source answers with an error. Redaction of identifier properties for app peers is
//! applied by the layer ([`super::post_process`]) using [`is_identifier`].

use std::collections::BTreeMap;

use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::{self, response::Result as R, SelinuxMode};

use super::{Ctx, Source, Topic};

/// Whether a property holds a device identifier, withheld from app peers: serial numbers,
/// IMEI/MEID/ICCID and hardware addresses.
pub fn is_identifier(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    ["serial", "imei", "meid", "iccid", "bt.address", "wifi.address", "macaddr"].iter().any(|k| n.contains(k)) || n.split(['.', '_', '-']).any(|seg| seg == "mac")
}

/// Reads system properties. The real implementation is bionic; tests use a map.
pub trait PropReader: Send + Sync {
    /// Every property, by name.
    fn all(&self) -> Result<BTreeMap<String, String>, String>;
}

/// bionic `__system_property_*` (Android only; elsewhere an error).
pub struct Bionic;

impl PropReader for Bionic {
    fn all(&self) -> Result<BTreeMap<String, String>, String> {
        sys::all()
    }
}

#[cfg(target_os = "android")]
mod sys {
    use std::collections::BTreeMap;
    use std::ffi::{c_char, c_void, CStr};

    #[repr(C)]
    pub struct PropInfo {
        _private: [u8; 0],
    }

    extern "C" {
        fn __system_property_foreach(cb: extern "C" fn(pi: *const PropInfo, cookie: *mut c_void), cookie: *mut c_void) -> i32;
        fn __system_property_read_callback(pi: *const PropInfo, callback: extern "C" fn(cookie: *mut c_void, name: *const c_char, value: *const c_char, serial: u32), cookie: *mut c_void);
    }

    extern "C" fn on_value(cookie: *mut c_void, name: *const c_char, value: *const c_char, _serial: u32) {
        // SAFETY: cookie is the &mut BTreeMap passed through on_prop; name/value are valid C
        // strings for the duration of the callback (bionic contract).
        unsafe {
            let out = &mut *(cookie as *mut BTreeMap<String, String>);
            let n = CStr::from_ptr(name).to_string_lossy().into_owned();
            let v = CStr::from_ptr(value).to_string_lossy().into_owned();
            out.insert(n, v);
        }
    }

    extern "C" fn on_prop(pi: *const PropInfo, cookie: *mut c_void) {
        if pi.is_null() {
            return;
        }
        // SAFETY: pi comes from __system_property_foreach; cookie is passed through unchanged.
        unsafe { __system_property_read_callback(pi, on_value, cookie) };
    }

    pub fn all() -> Result<BTreeMap<String, String>, String> {
        let mut out: BTreeMap<String, String> = BTreeMap::new();
        // SAFETY: the callbacks only touch `out` through the cookie, which outlives the call.
        let rc = unsafe { __system_property_foreach(on_prop, &mut out as *mut _ as *mut c_void) };
        if rc != 0 {
            return Err(format!("__system_property_foreach failed ({rc})"));
        }
        Ok(out)
    }
}

#[cfg(not(target_os = "android"))]
mod sys {
    use std::collections::BTreeMap;

    pub fn all() -> Result<BTreeMap<String, String>, String> {
        Err("system properties exist only on Android".into())
    }
}

/// `"locked"` / `"unlocked"` / `""` from ro.boot.flash.locked, else ro.boot.vbmeta.device_state.
pub fn bootloader_state(p: &BTreeMap<String, String>) -> String {
    let g = |k: &str| p.get(k).map(|s| s.trim()).unwrap_or("");
    match g("ro.boot.flash.locked") {
        "1" => return "locked".into(),
        "0" => return "unlocked".into(),
        _ => {}
    }
    match g("ro.boot.vbmeta.device_state") {
        "locked" => "locked".into(),
        "unlocked" => "unlocked".into(),
        _ => String::new(),
    }
}

/// adb is enabled when the USB config contains adb or adbd is running.
pub fn adb_enabled(p: &BTreeMap<String, String>) -> bool {
    let has_adb = |k: &str| p.get(k).is_some_and(|v| v.split(',').any(|f| f.trim() == "adb"));
    has_adb("persist.sys.usb.config") || has_adb("sys.usb.config") || p.get("init.svc.adbd").is_some_and(|v| v == "running")
}

/// Facts the security topic needs beyond properties.
pub struct SecurityExtras {
    pub selinux: SelinuxMode,
    pub kernel_release: String,
    pub root_provider: String,
}

/// Builds SecurityInfo from properties (pure; `meta` left empty).
pub fn security_from(p: &BTreeMap<String, String>, x: &SecurityExtras) -> v1::SecurityInfo {
    let g = |k: &str| p.get(k).cloned().unwrap_or_default();
    v1::SecurityInfo {
        meta: None,
        selinux: x.selinux as i32,
        verified_boot_state: g("ro.boot.verifiedbootstate"),
        bootloader_locked: bootloader_state(p),
        encryption_state: g("ro.crypto.state"),
        encryption_type: g("ro.crypto.type"),
        debuggable: g("ro.debuggable") == "1",
        secure: g("ro.secure") == "1",
        adb_enabled: adb_enabled(p),
        security_patch: g("ro.build.version.security_patch"),
        vendor_security_patch: g("ro.vendor.build.security_patch"),
        kernel_release: x.kernel_release.clone(),
        root_provider: x.root_provider.clone(),
        build_type: g("ro.build.type"),
        build_tags: g("ro.build.tags"),
    }
}

/// The `props` source.
pub struct PropsSource {
    pub reader: Box<dyn PropReader>,
    /// SELinux mode, read on every call (it can change at runtime).
    pub selinux: Box<dyn Fn() -> SelinuxMode + Send + Sync>,
    pub kernel_release: String,
    pub root_provider: String,
}

impl Source for PropsSource {
    fn name(&self) -> &str {
        super::PROPS
    }
    fn topics(&self) -> &[Topic] {
        &[Topic::Security, Topic::Properties]
    }
    fn fetch(&self, ctx: &Ctx<'_>) -> Result<R, ApiError> {
        let all = self.reader.all().map_err(|e| ApiError::new(ErrorCode::CapabilityUnavailable, ctx.op, e).backend(super::PROPS))?;
        match ctx.topic {
            Topic::Properties => {
                // The prefix filter is applied by the layer; avoid building the rest twice.
                let properties = all.into_iter().filter(|(n, _)| n.starts_with(&ctx.req.filter)).map(|(name, value)| v1::Property { name, value }).collect();
                Ok(R::DiagProperties(v1::PropertyList { meta: None, properties, redacted: vec![] }))
            }
            Topic::Security => {
                let x = SecurityExtras { selinux: (self.selinux)(), kernel_release: self.kernel_release.clone(), root_provider: self.root_provider.clone() };
                Ok(R::DiagSecurity(security_from(&all, &x)))
            }
            _ => Err(ApiError::new(ErrorCode::UnsupportedOperation, ctx.op, "props does not serve this topic")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn identifier_rules() {
        for n in ["ro.serialno", "ro.boot.serialno", "ro.boot.ap_serial", "vendor.ril.imei", "persist.radio.meid", "gsm.sim.iccid", "ro.boot.wifimacaddr", "persist.vendor.wifi.address", "ro.bt.address", "vendor.wlan.mac", "ro.boot.btmacaddr", "persist.sys.mac_address"] {
            assert!(is_identifier(n), "{n}");
        }
        for n in ["ro.build.type", "ro.product.model", "ro.boot.verifiedbootstate", "ro.machine", "persist.sys.timezone", "ro.hardware.egl", "dalvik.vm.isa.arm64.variant"] {
            assert!(!is_identifier(n), "{n}");
        }
    }

    #[test]
    fn security_from_properties() {
        let p = map(&[
            ("ro.boot.verifiedbootstate", "orange"),
            ("ro.boot.flash.locked", "0"),
            ("ro.crypto.state", "encrypted"),
            ("ro.crypto.type", "file"),
            ("ro.debuggable", "0"),
            ("ro.secure", "1"),
            ("persist.sys.usb.config", "mtp,adb"),
            ("ro.build.version.security_patch", "2026-11-05"),
            ("ro.vendor.build.security_patch", "2026-11-01"),
            ("ro.build.type", "user"),
            ("ro.build.tags", "release-keys"),
        ]);
        let s = security_from(&p, &SecurityExtras { selinux: SelinuxMode::Enforcing, kernel_release: "6.1.99".into(), root_provider: "kernelsu".into() });
        assert_eq!(s.verified_boot_state, "orange");
        assert_eq!(s.bootloader_locked, "unlocked");
        assert_eq!((s.encryption_state.as_str(), s.encryption_type.as_str()), ("encrypted", "file"));
        assert!(!s.debuggable && s.secure && s.adb_enabled);
        assert_eq!(s.selinux, SelinuxMode::Enforcing as i32);
        assert_eq!((s.kernel_release.as_str(), s.root_provider.as_str()), ("6.1.99", "kernelsu"));
        assert_eq!((s.build_type.as_str(), s.build_tags.as_str()), ("user", "release-keys"));
        assert_eq!(s.vendor_security_patch, "2026-11-01");
    }

    #[test]
    fn bootloader_and_adb_fallbacks() {
        assert_eq!(bootloader_state(&map(&[("ro.boot.vbmeta.device_state", "locked")])), "locked");
        assert_eq!(bootloader_state(&map(&[("ro.boot.flash.locked", "1"), ("ro.boot.vbmeta.device_state", "unlocked")])), "locked");
        assert_eq!(bootloader_state(&map(&[])), "");
        assert!(adb_enabled(&map(&[("sys.usb.config", "adb")])));
        assert!(adb_enabled(&map(&[("init.svc.adbd", "running")])));
        assert!(!adb_enabled(&map(&[("persist.sys.usb.config", "mtp"), ("init.svc.adbd", "stopped")])));
        assert!(!adb_enabled(&map(&[("sys.usb.config", "adbx")])));
    }

    #[test]
    fn props_off_android_is_an_error() {
        #[cfg(not(target_os = "android"))]
        assert!(Bionic.all().is_err());
    }
}
