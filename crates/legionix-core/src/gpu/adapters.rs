//! Port implementations over `legionix-hal` primitives.
//!
//! This is the only place where the domain's vocabulary meets sysfs. Adapters
//! translate and propagate; they never decide. `legionix-hal` cannot implement
//! the ports itself because the dependency direction is `core -> hal`.

use legionix_hal::gpu::{consumers, drm, firmware, hygiene, modules, pci};

use super::mode::GpuMode;
use super::model::{
    ConsumerFactScan, ConsumerHolderFact, ConsumerProcessFact, DgpuOpenNodeDetail,
    DiscreteDriverBinding, DisplayOutput, DriverBinding, GpuConsumer, GpuDevice, GpuRole,
    ModeExpectation, OutputKind, OutputState, PowerState, is_protected_process_name,
};
use super::ports::*;

const EXPECTATION_PATH: &str = "/var/lib/legionix/gpu-expectation";
const BOOT_ID_PATH: &str = "/proc/sys/kernel/random/boot_id";

fn describe(error: impl std::fmt::Display) -> String {
    error.to_string()
}

pub struct FirmwareAdapter;

impl FirmwareModePort for FirmwareAdapter {
    fn available(&self) -> bool {
        firmware::available()
    }

    fn supported_modes(&self) -> PortResult<Vec<GpuMode>> {
        let raw = firmware::supported_modes().map_err(describe)?;
        Ok(raw.into_iter().filter_map(GpuMode::from_raw).collect())
    }

    fn active_mode(&self) -> PortResult<GpuMode> {
        let raw = firmware::active_mode().map_err(describe)?;
        GpuMode::from_raw(raw).ok_or_else(|| format!("firmware reported unknown GPU mode {raw}"))
    }

    fn write_mode(&self, mode: GpuMode) -> PortResult<()> {
        firmware::write_mode(mode.raw()).map_err(describe)
    }

    fn deactivation_supported(&self) -> bool {
        firmware::deactivation_supported()
    }

    fn deactivate_discrete(&self) -> PortResult<()> {
        firmware::deactivate_discrete().map_err(describe)
    }
}

pub struct DeviceAdapter;

/// Role from the PCI topology, not from VRAM size or naming.
///
/// `boot_vga` marks the function firmware chose to drive the boot display; on
/// a switchable machine that is the integrated GPU in Hybrid boots and the
/// discrete one in dGPU-only boots. NVIDIA is discrete on every supported
/// Legion; anything else that is not NVIDIA is the integrated part.
fn role_of(function: &pci::DisplayFunction) -> GpuRole {
    if function.is_nvidia() {
        GpuRole::Discrete
    } else {
        GpuRole::Integrated
    }
}

fn power_of(function: &pci::DisplayFunction) -> PowerState {
    match function.runtime_status.as_deref() {
        Some("active") | Some("resuming") => PowerState::Active,
        Some("suspended") => PowerState::Suspended,
        // "suspending" is a transition, not a settled state.
        Some(_) => PowerState::Unknown,
        None => match function.power_state.as_deref() {
            Some(state) if state.eq_ignore_ascii_case("D0") => PowerState::Active,
            Some(state)
                if state
                    .get(..2)
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case("D3")) =>
            {
                PowerState::Suspended
            }
            _ => PowerState::Unknown,
        },
    }
}

impl DevicePort for DeviceAdapter {
    fn devices(&self) -> PortResult<Vec<GpuDevice>> {
        let functions = pci::display_functions().map_err(describe)?;
        // Model names come from the telemetry facade, which already knows how
        // to ask each vendor; absence is reported as absence.
        let models: Vec<(String, Option<String>)> = legionix_hal::gpu::discover()
            .iter()
            .map(|gpu| (gpu.id(), gpu.model()))
            .collect();
        Ok(functions
            .into_iter()
            .map(|function| {
                let model = models
                    .iter()
                    .find(|(id, _)| *id == function.address)
                    .and_then(|(_, model)| model.clone());
                GpuDevice {
                    role: role_of(&function),
                    vendor: function.vendor_name().to_string(),
                    // Three states, because an unreadable binding must never
                    // read as "no driver": the unload gate depends on it.
                    driver: match &function.driver {
                        Some(Some(_)) => DriverBinding::Bound,
                        Some(None) => DriverBinding::Unbound,
                        None => DriverBinding::Unknown,
                    },
                    power: power_of(&function),
                    boot_display_owner: function.boot_vga,
                    address: function.address,
                    model,
                }
            })
            .collect())
    }

    fn discrete_recovery_device(&self) -> PortResult<Option<DiscreteRecoveryDevice>> {
        let functions = pci::display_functions().map_err(describe)?;
        let nvidia: Vec<_> = functions
            .iter()
            .filter(|function| function.is_nvidia())
            .collect();
        let ([] | [_]) = nvidia.as_slice() else {
            return Err("multiple NVIDIA display functions make recovery ambiguous".into());
        };
        let Some(function) = nvidia.first() else {
            return Ok(None);
        };
        let binding = match function.driver.as_ref() {
            Some(Some(driver)) if driver == "nvidia" => DiscreteDriverBinding::Nvidia,
            Some(Some(_)) => DiscreteDriverBinding::Foreign,
            Some(None) => DiscreteDriverBinding::Unbound,
            None => DiscreteDriverBinding::Unknown,
        };
        let (cards, _) = drm::topology().map_err(describe)?;
        let nvidia_drm_available = cards.iter().any(|card| {
            card.pci_address == function.address
                && card.node_present
                && card
                    .driver
                    .as_ref()
                    .is_some_and(|driver| driver.as_deref() == Some("nvidia"))
        });
        let probe_eligible =
            binding == DiscreteDriverBinding::Unbound && function.allows_nvidia_probe();
        Ok(Some(DiscreteRecoveryDevice {
            address: function.address.clone(),
            binding,
            nvidia_drm_available,
            probe_eligible,
        }))
    }

    fn probe_discrete(&self, address: &str) -> PortResult<()> {
        pci::probe_nvidia(address).map_err(describe)
    }

    fn reprobe(&self) -> PortResult<String> {
        pci::reprobe().map_err(describe)
    }
}

pub struct DisplayAdapter;

fn output_kind(kind: drm::ConnectorKind) -> OutputKind {
    match kind {
        drm::ConnectorKind::Internal => OutputKind::Internal,
        drm::ConnectorKind::Hdmi => OutputKind::Hdmi,
        drm::ConnectorKind::DisplayPort => OutputKind::DisplayPort,
        drm::ConnectorKind::Other => OutputKind::Other,
    }
}

fn output_state(state: drm::ConnectorState) -> OutputState {
    match state {
        drm::ConnectorState::Connected => OutputState::Connected,
        drm::ConnectorState::Disconnected => OutputState::Disconnected,
        drm::ConnectorState::Unknown => OutputState::Unknown,
    }
}

impl DisplayPort for DisplayAdapter {
    fn outputs(&self) -> PortResult<Vec<DisplayOutput>> {
        let (cards, connectors) = drm::topology().map_err(describe)?;
        let functions = pci::display_functions().map_err(describe)?;
        let mut outputs = Vec::new();
        for connector in connectors {
            let Some(card) = cards.iter().find(|card| card.name == connector.card) else {
                // A connector whose card vanished mid-scan is evidence we do
                // not have; dropping it silently could hide a lit output from
                // the unload gate.
                return Err(format!(
                    "connector {} references unknown card {}",
                    connector.name, connector.card
                ));
            };
            // Ownership comes from the PCI vendor of the card's function, which
            // is readable even when the driver binding is not.
            let owner = match functions
                .iter()
                .find(|function| function.address == card.pci_address)
            {
                Some(function) if function.is_nvidia() => GpuRole::Discrete,
                Some(_) => GpuRole::Integrated,
                None => {
                    return Err(format!(
                        "card {} has no display-class PCI function at {}",
                        card.name, card.pci_address
                    ));
                }
            };
            outputs.push(DisplayOutput {
                name: connector.name,
                kind: output_kind(connector.kind),
                owner,
                state: output_state(connector.state),
                enabled: connector.enabled,
            });
        }
        Ok(outputs)
    }
}

pub struct DriverAdapter;

impl DriverPort for DriverAdapter {
    fn loaded_modules(&self) -> PortResult<Vec<String>> {
        modules::loaded().map_err(describe)
    }

    fn blocked_at_boot(&self) -> PortResult<bool> {
        modules::blocked_at_boot().map_err(describe)
    }

    fn managed_blocked_at_boot(&self) -> PortResult<bool> {
        modules::managed_blocked_at_boot().map_err(describe)
    }

    fn foreign_blocked_at_boot(&self) -> PortResult<bool> {
        modules::foreign_blocked_at_boot().map_err(describe)
    }

    fn load(&self) -> PortResult<()> {
        modules::load().map_err(describe)
    }

    fn unload(&self) -> PortResult<()> {
        modules::unload().map_err(describe)
    }

    fn set_blocked_at_boot(&self, blocked: bool) -> PortResult<()> {
        modules::set_blocked_at_boot(blocked).map_err(describe)
    }

    fn nvidia_framebuffer_disabled(&self) -> PortResult<bool> {
        modules::nvidia_framebuffer_disabled().map_err(describe)
    }

    fn set_nvidia_framebuffer_disabled(&self, disabled: bool) -> PortResult<()> {
        modules::set_nvidia_framebuffer_disabled(disabled).map_err(describe)
    }
}

pub struct ConsumerAdapter;

fn process_fact(process: consumers::ProcessFacts) -> ConsumerProcessFact {
    ConsumerProcessFact {
        pid: process.pid,
        ppid: process.ppid,
        start_time_ticks: process.start_time_ticks,
        uid: process.uid,
        comm: process.comm,
        exe: process.exe,
        command: process.cmdline,
        cgroup: process.cgroup,
    }
}

fn consumer_fact_scan() -> PortResult<ConsumerFactScan> {
    let found = consumers::dgpu_consumers_checked().map_err(describe)?;
    Ok(ConsumerFactScan {
        scan_complete: found.scan_complete,
        holders: found
            .consumers
            .into_iter()
            .map(|holder| ConsumerHolderFact {
                process: process_fact(holder.process),
                open_nodes: holder
                    .open_nodes
                    .into_iter()
                    .map(|node| DgpuOpenNodeDetail {
                        fd: node.fd,
                        target: node.target,
                    })
                    .collect(),
                ancestors: holder.ancestors.into_iter().map(process_fact).collect(),
                ancestor_chain_complete: holder.ancestor_chain_complete,
            })
            .collect(),
    })
}

impl ConsumerPort for ConsumerAdapter {
    fn consumers(&self) -> PortResult<Vec<GpuConsumer>> {
        let found = consumer_fact_scan()?;
        if !found.scan_complete {
            return Err("dGPU consumer scan was incomplete".into());
        }
        Ok(found
            .holders
            .into_iter()
            .map(|holder| GpuConsumer {
                // The legacy summary names exact FD holders only. Detailed
                // ancestry classification belongs to the caller-scoped
                // inventory, where a proved application boundary exists.
                system_owned: is_protected_process_name(&holder.process.comm),
                pid: holder.process.pid,
                name: holder.process.comm,
            })
            .collect())
    }

    fn consumer_facts(&self) -> PortResult<ConsumerFactScan> {
        consumer_fact_scan()
    }
}

pub struct HygieneAdapter;

impl HygienePort for HygieneAdapter {
    fn purge_managed_files(&self) -> (Vec<String>, Option<String>) {
        hygiene::purge_managed_files()
    }
}

pub struct ExpectationFile;

fn parse_expectation(text: &str) -> Option<ModeExpectation> {
    let mut version = None;
    let mut mode = None;
    let mut boot_id = None;
    for line in text.lines() {
        match line.split_once('=') {
            Some(("version", value)) => version = value.trim().parse::<u32>().ok(),
            Some(("mode", value)) => mode = value.trim().parse::<u32>().ok(),
            Some(("boot_id", value)) => boot_id = Some(value.trim().to_string()),
            // Unknown keys are future additive fields, not errors.
            _ => {}
        }
    }
    version?;
    Some(ModeExpectation {
        mode: GpuMode::from_raw(mode?)?,
        boot_id: boot_id?,
    })
}

impl ExpectationStore for ExpectationFile {
    fn load(&self) -> PortResult<Option<ModeExpectation>> {
        match std::fs::read_to_string(EXPECTATION_PATH) {
            Ok(text) => Ok(parse_expectation(&text)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(describe(error)),
        }
    }

    fn save(&self, expectation: &ModeExpectation) -> PortResult<()> {
        let path = std::path::Path::new(EXPECTATION_PATH);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(describe)?;
        }
        let body = format!(
            "version=1\nmode={}\nboot_id={}\n",
            expectation.mode.raw(),
            expectation.boot_id
        );
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, body).map_err(describe)?;
        std::fs::rename(&tmp, path).map_err(describe)
    }

    fn clear(&self) -> PortResult<()> {
        match std::fs::remove_file(EXPECTATION_PATH) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(describe(error)),
            _ => Ok(()),
        }
    }

    fn current_boot_id(&self) -> PortResult<String> {
        std::fs::read_to_string(BOOT_ID_PATH)
            .map(|value| value.trim().to_string())
            .map_err(describe)
    }
}

/// The service wired to real hardware.
pub type SystemGpuService = super::service::GpuService<
    FirmwareAdapter,
    DeviceAdapter,
    DisplayAdapter,
    DriverAdapter,
    ConsumerAdapter,
    HygieneAdapter,
    ExpectationFile,
>;

/// Build the production service.
pub fn system_service() -> SystemGpuService {
    super::service::GpuService::new(
        FirmwareAdapter,
        DeviceAdapter,
        DisplayAdapter,
        DriverAdapter,
        ConsumerAdapter,
        HygieneAdapter,
        ExpectationFile,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expectation_parsing_requires_every_field_and_a_version() {
        let parsed = parse_expectation("version=1\nmode=1\nboot_id=abc\n").expect("parsed");
        assert_eq!(parsed.mode, GpuMode::IGpuOnly);
        assert_eq!(parsed.boot_id, "abc");

        assert!(parse_expectation("mode=1\nboot_id=abc\n").is_none());
        assert!(parse_expectation("version=1\nboot_id=abc\n").is_none());
        assert!(parse_expectation("version=1\nmode=1\n").is_none());
        assert!(parse_expectation("version=1\nmode=9\nboot_id=abc\n").is_none());
    }

    #[test]
    fn unknown_keys_are_tolerated_so_the_record_can_grow() {
        let parsed =
            parse_expectation("version=1\nmode=3\nboot_id=abc\nfuture=x\n").expect("parsed");
        assert_eq!(parsed.mode, GpuMode::DGpuOnly);
    }

    #[test]
    fn runtime_status_wins_over_power_state_and_transitions_stay_unknown() {
        let function = |runtime: Option<&str>, power: Option<&str>| pci::DisplayFunction {
            address: "0000:01:00.0".into(),
            vendor_id: 0x10de,
            driver: Some(None),
            driver_override: Some(String::new()),
            power_state: power.map(str::to_string),
            runtime_status: runtime.map(str::to_string),
            boot_vga: false,
        };
        assert_eq!(
            power_of(&function(Some("active"), Some("D3cold"))),
            PowerState::Active
        );
        assert_eq!(
            power_of(&function(Some("suspended"), Some("D0"))),
            PowerState::Suspended
        );
        assert_eq!(
            power_of(&function(Some("suspending"), Some("D0"))),
            PowerState::Unknown
        );
        assert_eq!(power_of(&function(None, Some("D0"))), PowerState::Active);
        assert_eq!(
            power_of(&function(None, Some("D3hot"))),
            PowerState::Suspended
        );
        assert_eq!(power_of(&function(None, None)), PowerState::Unknown);
    }

    #[test]
    fn nvidia_functions_are_discrete_and_others_integrated() {
        let function = |vendor_id| pci::DisplayFunction {
            address: "0000:01:00.0".into(),
            vendor_id,
            driver: Some(None),
            driver_override: Some(String::new()),
            power_state: None,
            runtime_status: None,
            boot_vga: false,
        };
        assert_eq!(role_of(&function(0x10de)), GpuRole::Discrete);
        assert_eq!(role_of(&function(0x1002)), GpuRole::Integrated);
        assert_eq!(role_of(&function(0x8086)), GpuRole::Integrated);
    }
}
