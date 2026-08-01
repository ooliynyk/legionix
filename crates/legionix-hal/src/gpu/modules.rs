//! Vendor kernel-module lifecycle for the discrete GPU.
//!
//! Mechanics only. Whether removing the driver is safe is decided by the
//! domain, which owns the display and consumer evidence; this module just
//! performs the requested change, verifies it by read-back and rolls back its
//! own partial work.

const NVIDIA_BLACKLIST_PATH: &str = "/etc/modprobe.d/legionix-nvidia-blacklist.conf";
const NVIDIA_FRAMEBUFFER_PATH: &str = "/etc/modprobe.d/legionix-nvidia-framebuffer.conf";

/// Dependency-reverse order: `nvidia` can only go once its users are gone.
const UNLOAD_ORDER: [&str; 4] = ["nvidia_uvm", "nvidia_drm", "nvidia_modeset", "nvidia"];

/// `modprobe nvidia_drm modeset=1` pulls `nvidia` and `nvidia_modeset` in via
/// depmod; `nvidia_uvm` is separate because CUDA needs it explicitly.
const LOAD_STEPS: [&[&str]; 2] = [&["nvidia_drm", "modeset=1"], &["nvidia_uvm"]];

const REQUIRED_AFTER_LOAD: [&str; 4] = ["nvidia", "nvidia_modeset", "nvidia_drm", "nvidia_uvm"];

fn framebuffer_body() -> &'static str {
    "# Managed by legionix. NVIDIA framebuffer is disabled when it is not boot_vga.\n\
     options nvidia_drm fbdev=0\n"
}

/// Whether Legionix's NVIDIA framebuffer override is installed.
///
/// This reads only the product-owned file. Other module configuration is left
/// untouched, so the product never claims ownership of an administrator's
/// unrelated NVIDIA policy.
pub fn nvidia_framebuffer_disabled() -> std::io::Result<bool> {
    match std::fs::read_to_string(NVIDIA_FRAMEBUFFER_PATH) {
        Ok(text) => Ok(text
            .lines()
            .any(|line| line.trim() == "options nvidia_drm fbdev=0")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn rebuild_initramfs() -> std::io::Result<()> {
    let (program, args): (&str, &[&str]) = if std::path::Path::new("/usr/bin/mkinitcpio").is_file()
    {
        ("mkinitcpio", &["-P"])
    } else if std::path::Path::new("/usr/bin/dracut").is_file() {
        ("dracut", &["--regenerate-all", "--force"])
    } else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "neither mkinitcpio nor dracut is available",
        ));
    };
    let output = std::process::Command::new(program).args(args).output()?;
    if output.status.success() {
        return Ok(());
    }
    Err(std::io::Error::other(format!(
        "{program} {} failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr).trim()
    )))
}

/// Install or remove the product-owned NVIDIA framebuffer override and rebuild
/// initramfs so the next boot uses the requested policy.
pub fn set_nvidia_framebuffer_disabled(disabled: bool) -> std::io::Result<()> {
    let path = std::path::Path::new(NVIDIA_FRAMEBUFFER_PATH);
    let previous = match std::fs::read(path) {
        Ok(body) => Some(body),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    if disabled {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, framebuffer_body())?;
    } else {
        match std::fs::remove_file(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            result => result?,
        }
    }
    if let Err(error) = rebuild_initramfs() {
        match previous {
            Some(body) => std::fs::write(path, body)?,
            None => match std::fs::remove_file(path) {
                Err(remove_error) if remove_error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(std::io::Error::other(format!(
                        "initramfs rebuild failed: {error}; rollback failed: {remove_error}"
                    )));
                }
                _ => {}
            },
        }
        return Err(error);
    }
    match nvidia_framebuffer_disabled()? {
        observed if observed == disabled => Ok(()),
        observed => Err(std::io::Error::other(format!(
            "NVIDIA framebuffer read-back failed: requested_disabled={disabled}, observed_disabled={observed}"
        ))),
    }
}

/// Blacklist every ancillary module too, so udev cannot pull `nvidia_drm` in
/// as a dependency of something else.
fn blacklist_body() -> &'static str {
    "# Managed by legionix. Delete this file to allow NVIDIA at boot.\n\
     blacklist nvidia\n\
     blacklist nvidia_drm\n\
     blacklist nvidia_modeset\n\
     blacklist nvidia_uvm\n"
}

/// NVIDIA modules currently in `/proc/modules`, in unload order.
///
/// Propagates the read error: an unreadable `/proc/modules` must not be
/// mistaken for "no modules loaded".
pub fn loaded() -> std::io::Result<Vec<String>> {
    let text = std::fs::read_to_string("/proc/modules")?;
    let present: Vec<String> = text
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|name| UNLOAD_ORDER.contains(name))
        .map(str::to_string)
        .collect();
    Ok(UNLOAD_ORDER
        .iter()
        .filter(|module| present.iter().any(|name| name == *module))
        .map(|module| (*module).to_string())
        .collect())
}

/// Whether anything prevents the vendor driver from loading at the next boot.
///
/// Detects our own file, third-party `modprobe.d` blacklists and the kernel
/// command line, because the UI must not show "allowed" while the driver is in
/// fact blocked. A read error is an error, never "not blocked".
pub fn blocked_at_boot() -> std::io::Result<bool> {
    Ok(managed_blocked_at_boot()? || foreign_blocked_at_boot()?)
}

/// Whether the product-owned blacklist exists. This identity is kept
/// separate so recovery never mistakes administrator policy for ours.
pub fn managed_blocked_at_boot() -> std::io::Result<bool> {
    std::fs::exists(NVIDIA_BLACKLIST_PATH)
}

/// Whether an administrator/third party or the kernel command line blocks
/// NVIDIA. Read-only: Legionix never edits these sources.
pub fn foreign_blocked_at_boot() -> std::io::Result<bool> {
    for dir in ["/etc/modprobe.d", "/run/modprobe.d", "/usr/lib/modprobe.d"] {
        let entries = match std::fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        for entry in entries {
            let path = entry?.path();
            if path == std::path::Path::new(NVIDIA_BLACKLIST_PATH) {
                continue;
            }
            if path.extension().and_then(|ext| ext.to_str()) != Some("conf") {
                continue;
            }
            let text = std::fs::read_to_string(&path)?;
            if blacklists_nvidia(&text) {
                return Ok(true);
            }
        }
    }
    let cmdline = std::fs::read_to_string("/proc/cmdline")?;
    Ok(cmdline_blocks_nvidia(&cmdline))
}

/// Whether a modprobe configuration blacklists the vendor driver.
fn blacklists_nvidia(text: &str) -> bool {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.starts_with('#'))
        .any(|line| {
            line.strip_prefix("blacklist ")
                .map(str::trim)
                .is_some_and(|module| UNLOAD_ORDER.contains(&module))
        })
}

/// Whether the kernel command line blocks the vendor driver.
fn cmdline_blocks_nvidia(cmdline: &str) -> bool {
    cmdline.split_whitespace().any(|token| {
        token
            .strip_prefix("modprobe.blacklist=")
            .is_some_and(|list| list.split(',').any(|module| UNLOAD_ORDER.contains(&module)))
    })
}

pub fn set_blocked_at_boot(blocked: bool) -> std::io::Result<()> {
    let path = std::path::Path::new(NVIDIA_BLACKLIST_PATH);
    let result = if blocked {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, blacklist_body())
    } else {
        match std::fs::remove_file(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    };
    // Read-back is the verdict, not the write's return value.
    result?;
    match managed_blocked_at_boot() {
        Ok(after) if after == blocked => {
            log::info!("nvidia boot blacklist applied: blocked={blocked}");
            Ok(())
        }
        Ok(after) => Err(std::io::Error::other(format!(
            "nvidia boot blacklist read-back failed: requested={blocked}, observed={after}"
        ))),
        Err(error) => Err(std::io::Error::other(format!(
            "nvidia boot blacklist read-back unavailable: {error}"
        ))),
    }
}

/// Load the driver. Additive, so a failure restores the exact prior module set.
pub fn load() -> std::io::Result<()> {
    if foreign_blocked_at_boot()? {
        return Err(std::io::Error::other(
            "refusing to load NVIDIA modules around a foreign or kernel boot policy",
        ));
    }
    let before = loaded()?;
    log::info!("nvidia load requested; loaded_before={}", before.join(","));
    for args in LOAD_STEPS {
        log::info!("nvidia load: modprobe {}", args.join(" "));
        let output = std::process::Command::new("modprobe").args(args).output();
        let failure = match output {
            Err(error) => Some(format!("failed to run modprobe: {error}")),
            Ok(output) if !output.status.success() => {
                Some(String::from_utf8_lossy(&output.stderr).trim().to_string())
            }
            Ok(_) => None,
        };
        if let Some(detail) = failure {
            let rollback = unload_modules_added_since(&before);
            return Err(std::io::Error::other(format!(
                "modprobe {}: {detail}; rollback={rollback}",
                args.join(" ")
            )));
        }
    }
    let after = match loaded() {
        Ok(after) => after,
        Err(error) => {
            let rollback = unload_modules_added_since(&before);
            return Err(std::io::Error::other(format!(
                "NVIDIA module load read-back unavailable: {error}; rollback={rollback}"
            )));
        }
    };
    let missing: Vec<&str> = REQUIRED_AFTER_LOAD
        .into_iter()
        .filter(|module| !after.iter().any(|name| name == module))
        .collect();
    if !missing.is_empty() {
        let rollback = unload_modules_added_since(&before);
        return Err(std::io::Error::other(format!(
            "NVIDIA module load read-back failed; missing: {}; rollback={rollback}",
            missing.join(", ")
        )));
    }
    log::info!("nvidia load finished; loaded_after={}", after.join(","));
    Ok(())
}

/// Remove the driver. The caller must already have established that this is
/// safe; the only verification done here is that the modules really went away.
pub fn unload() -> std::io::Result<()> {
    let before = loaded()?;
    log::info!(
        "nvidia unload requested; loaded_before={}",
        before.join(",")
    );
    let mut removed = Vec::new();
    for module in UNLOAD_ORDER {
        if !before.iter().any(|name| name == module) {
            continue;
        }
        let output = std::process::Command::new("rmmod").arg(module).output();
        match output {
            Err(error) => {
                let rollback = reload(&removed);
                return Err(std::io::Error::other(format!(
                    "failed to run rmmod {module}: {error}; rollback={rollback}"
                )));
            }
            Ok(output) if !output.status.success() => {
                let stderr = String::from_utf8_lossy(&output.stderr);
                // A module that raced us out of the kernel is not a failure.
                if stderr.contains("is not currently loaded") {
                    continue;
                }
                let rollback = reload(&removed);
                return Err(std::io::Error::other(format!(
                    "rmmod {module}: {}; rollback={rollback}",
                    stderr.trim()
                )));
            }
            Ok(_) => removed.push(module.to_string()),
        }
    }
    let remaining = match loaded() {
        Ok(remaining) => remaining,
        Err(error) => {
            let rollback = reload(&removed);
            return Err(std::io::Error::other(format!(
                "NVIDIA module unload read-back unavailable: {error}; rollback={rollback}"
            )));
        }
    };
    if !remaining.is_empty() {
        let rollback = reload(&removed);
        return Err(std::io::Error::other(format!(
            "NVIDIA module unload read-back failed; still loaded: {}; rollback={rollback}",
            remaining.join(", ")
        )));
    }
    log::info!("nvidia unload finished; read-back is empty");
    Ok(())
}

/// Parameters a module must be reloaded with, so a rollback cannot bring it
/// back in a different configuration than the one it had.
fn load_arguments(module: &str) -> Vec<String> {
    LOAD_STEPS
        .iter()
        .find(|step| step[0] == module)
        .map(|step| step.iter().map(|part| (*part).to_string()).collect())
        .unwrap_or_else(|| vec![module.to_string()])
}

/// Bring back exactly the modules this operation removed, with their original
/// parameters, and verify by set comparison.
fn reload(removed: &[String]) -> String {
    if removed.is_empty() {
        return "nothing to restore".to_string();
    }
    let mut errors = Vec::new();
    // Load order is the reverse of removal so dependencies come first.
    for module in removed.iter().rev() {
        let args = load_arguments(module);
        match std::process::Command::new("modprobe").args(&args).output() {
            Ok(output) if output.status.success() => {}
            Ok(output) => errors.push(format!(
                "modprobe {}: {}",
                args.join(" "),
                String::from_utf8_lossy(&output.stderr).trim()
            )),
            Err(error) => errors.push(format!("modprobe {}: {error}", args.join(" "))),
        }
    }
    match loaded() {
        Ok(after)
            if errors.is_empty()
                && removed
                    .iter()
                    .all(|module| after.iter().any(|name| name == module)) =>
        {
            "restored the removed modules".to_string()
        }
        Ok(after) => format!(
            "rollback incomplete: expected=[{}], loaded=[{}], errors=[{}]",
            removed.join(", "),
            after.join(", "),
            errors.join("; ")
        ),
        Err(error) => format!(
            "rollback read-back unavailable: {error}; errors=[{}]",
            errors.join("; ")
        ),
    }
}

/// Remove only what a failed load added, leaving the pre-operation set intact.
fn unload_modules_added_since(before: &[String]) -> String {
    let actual = match loaded() {
        Ok(actual) => actual,
        Err(error) => return format!("rollback refused: read-back unavailable: {error}"),
    };
    let mut errors = Vec::new();
    for module in UNLOAD_ORDER {
        let was_present = before.iter().any(|name| name == module);
        let is_present = actual.iter().any(|name| name == module);
        if was_present || !is_present {
            continue;
        }
        match std::process::Command::new("rmmod").arg(module).output() {
            Ok(output) if output.status.success() => {}
            Ok(output) => errors.push(format!(
                "rmmod {module}: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )),
            Err(error) => errors.push(format!("rmmod {module}: {error}")),
        }
    }
    match loaded() {
        Ok(after) if after == before && errors.is_empty() => {
            "restored exact pre-operation module set".to_string()
        }
        Ok(after) => format!(
            "rollback incomplete: expected=[{}], actual=[{}], errors=[{}]",
            before.join(", "),
            after.join(", "),
            errors.join("; ")
        ),
        Err(error) => format!(
            "rollback read-back unavailable: {error}; errors=[{}]",
            errors.join("; ")
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_third_party_blacklist_of_any_vendor_module_counts() {
        assert!(blacklists_nvidia("blacklist nvidia\n"));
        assert!(blacklists_nvidia("# comment\nblacklist nvidia_drm\n"));
        assert!(!blacklists_nvidia("# blacklist nvidia\n"));
        assert!(!blacklists_nvidia("blacklist amdgpu\n"));
        assert!(!blacklists_nvidia(
            "options nvidia NVreg_UsePageAttributeTable=1\n"
        ));
    }

    #[test]
    fn the_kernel_command_line_can_block_the_driver_too() {
        assert!(cmdline_blocks_nvidia(
            "quiet modprobe.blacklist=nvidia splash"
        ));
        assert!(cmdline_blocks_nvidia("modprobe.blacklist=foo,nvidia_drm"));
        assert!(!cmdline_blocks_nvidia("quiet splash"));
        assert!(!cmdline_blocks_nvidia("modprobe.blacklist=amdgpu"));
    }

    #[test]
    fn rollback_restores_the_original_module_parameters() {
        // nvidia_drm must come back with modeset=1: without it a dGPU-only
        // session loses its KMS device even though the module is present.
        assert_eq!(
            load_arguments("nvidia_drm"),
            vec!["nvidia_drm".to_string(), "modeset=1".to_string()]
        );
        assert_eq!(load_arguments("nvidia"), vec!["nvidia".to_string()]);
    }

    #[test]
    fn blacklist_body_covers_every_module_the_unload_order_knows() {
        let body = blacklist_body();
        for module in UNLOAD_ORDER {
            assert!(body.contains(module), "{module} missing from blacklist");
        }
    }

    #[test]
    fn load_steps_cover_every_required_module_through_dependencies() {
        // nvidia and nvidia_modeset arrive as nvidia_drm dependencies, so the
        // explicit steps must at least name nvidia_drm and nvidia_uvm.
        let named: Vec<&str> = LOAD_STEPS.iter().map(|step| step[0]).collect();
        assert!(named.contains(&"nvidia_drm"));
        assert!(named.contains(&"nvidia_uvm"));
        for module in REQUIRED_AFTER_LOAD {
            assert!(UNLOAD_ORDER.contains(&module), "{module} not removable");
        }
    }
}
