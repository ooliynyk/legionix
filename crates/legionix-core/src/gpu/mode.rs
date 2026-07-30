//! Firmware GPU working modes and the lifecycle of a transition between them.
//!
//! The effect of a transition is a documented property of the firmware
//! interface, not something to be guessed at runtime. See
//! `docs/knowledge/09-gamezone-wmi-interface.md` (methods 40-42 and 63-65)
//! and `docs/knowledge/02-bridge-kernel-module.md` (transaction contract).

use serde::{Deserialize, Serialize};

/// A working mode advertised by the platform firmware.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GpuMode {
    #[serde(rename = "hybrid")]
    Hybrid,
    #[serde(rename = "igpu_only")]
    IGpuOnly,
    #[serde(rename = "auto")]
    Auto,
    #[serde(rename = "dgpu_only")]
    DGpuOnly,
}

impl GpuMode {
    pub const ALL: [GpuMode; 4] = [
        GpuMode::Hybrid,
        GpuMode::IGpuOnly,
        GpuMode::Auto,
        GpuMode::DGpuOnly,
    ];

    pub fn from_raw(raw: u32) -> Option<Self> {
        match raw {
            0 => Some(GpuMode::Hybrid),
            1 => Some(GpuMode::IGpuOnly),
            2 => Some(GpuMode::Auto),
            3 => Some(GpuMode::DGpuOnly),
            _ => None,
        }
    }

    pub fn raw(self) -> u32 {
        match self {
            GpuMode::Hybrid => 0,
            GpuMode::IGpuOnly => 1,
            GpuMode::Auto => 2,
            GpuMode::DGpuOnly => 3,
        }
    }

    /// Whether this mode keeps the discrete GPU available to the kernel.
    pub fn keeps_discrete(self) -> bool {
        !matches!(self, GpuMode::IGpuOnly)
    }
}

/// When an accepted transition becomes the machine's actual display route.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransitionEffect {
    /// A policy-only move: the current boot already runs the requested route.
    AppliesNow,
    /// The route changes only after a restart, because the transition either
    /// powers the discrete GPU down without a kernel re-probe, or is queued
    /// by firmware as a next-boot mailbox command.
    RequiresReboot,
}

/// Documented effect of moving from `from` to `to`.
///
/// Only Hybrid and Auto are interchangeable within one boot: neither changes
/// `boot_vga`, PCI topology or connector ownership. Every transition that
/// enters or leaves iGPU-only or dGPU-only alters the physical route.
pub fn transition_effect(from: Option<GpuMode>, to: GpuMode) -> TransitionEffect {
    let policy_only = |mode: GpuMode| matches!(mode, GpuMode::Hybrid | GpuMode::Auto);
    match from {
        Some(from) if policy_only(from) && policy_only(to) => TransitionEffect::AppliesNow,
        // An unknown current mode cannot prove the route is unchanged.
        _ => TransitionEffect::RequiresReboot,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_mapping_round_trips_every_mode() {
        for mode in GpuMode::ALL {
            assert_eq!(GpuMode::from_raw(mode.raw()), Some(mode));
        }
        assert_eq!(GpuMode::from_raw(4), None);
    }

    #[test]
    fn hybrid_and_auto_are_interchangeable_within_one_boot() {
        for (from, to) in [
            (GpuMode::Hybrid, GpuMode::Auto),
            (GpuMode::Auto, GpuMode::Hybrid),
        ] {
            assert_eq!(
                transition_effect(Some(from), to),
                TransitionEffect::AppliesNow
            );
        }
    }

    #[test]
    fn every_transition_touching_a_single_gpu_mode_requires_reboot() {
        for exclusive in [GpuMode::IGpuOnly, GpuMode::DGpuOnly] {
            for other in GpuMode::ALL {
                assert_eq!(
                    transition_effect(Some(other), exclusive),
                    TransitionEffect::RequiresReboot,
                    "{other:?} -> {exclusive:?}"
                );
                assert_eq!(
                    transition_effect(Some(exclusive), other),
                    TransitionEffect::RequiresReboot,
                    "{exclusive:?} -> {other:?}"
                );
            }
        }
    }

    #[test]
    fn unknown_current_mode_never_claims_an_immediate_effect() {
        for to in GpuMode::ALL {
            assert_eq!(
                transition_effect(None, to),
                TransitionEffect::RequiresReboot
            );
        }
    }

    #[test]
    fn only_igpu_only_drops_the_discrete_gpu() {
        assert!(!GpuMode::IGpuOnly.keeps_discrete());
        for mode in [GpuMode::Hybrid, GpuMode::Auto, GpuMode::DGpuOnly] {
            assert!(mode.keeps_discrete(), "{mode:?}");
        }
    }
}
