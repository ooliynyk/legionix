//! DRM cards and their connectors.
//!
//! A connector's name carries its card and its type (`card1-HDMI-A-1`), and
//! its owning card resolves to a PCI address. That mapping is the only honest
//! source for "which GPU owns this port".

use std::path::{Path, PathBuf};

const DRM_ROOT: &str = "/sys/class/drm";
const DEV_ROOT: &str = "/dev/dri";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectorKind {
    Internal,
    Hdmi,
    DisplayPort,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectorState {
    Connected,
    Disconnected,
    Unknown,
}

/// One DRM card present in this boot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    /// `cardN`. Volatile across boots — never persist it.
    pub name: String,
    /// Stable PCI address of the owning function.
    pub pci_address: String,
    /// Bound driver: `Some(None)` is a proven absence, `None` unreadable.
    pub driver: Option<Option<String>>,
    pub node: PathBuf,
    pub node_present: bool,
}

/// One connector and the card that owns it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connector {
    pub name: String,
    pub card: String,
    pub kind: ConnectorKind,
    pub state: ConnectorState,
    /// Whether a modeset is active. `None` when the attribute could not be
    /// read: a gate must treat that as possibly-lit, never as dark.
    pub enabled: Option<bool>,
}

/// Classify by the connector-type segment of the DRM name.
///
/// Explicit identifiers only: the built-in panel is eDP/LVDS/DSI, and USB-C
/// alternate mode appears as a DisplayPort connector on the integrated GPU.
fn classify(connector_type: &str) -> ConnectorKind {
    let upper = connector_type.to_ascii_uppercase();
    if upper.starts_with("EDP") || upper.starts_with("LVDS") || upper.starts_with("DSI") {
        ConnectorKind::Internal
    } else if upper.starts_with("HDMI") {
        ConnectorKind::Hdmi
    } else if upper.starts_with("DP") {
        ConnectorKind::DisplayPort
    } else {
        ConnectorKind::Other
    }
}

fn is_card_name(name: &str) -> bool {
    name.strip_prefix("card")
        .is_some_and(|suffix| !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()))
}

fn read_trimmed(path: &Path) -> std::io::Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(value) => Ok(Some(value.trim().to_string())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Cards and connectors in one pass over `/sys/class/drm`.
pub fn topology() -> std::io::Result<(Vec<Card>, Vec<Connector>)> {
    let entries: Vec<_> = std::fs::read_dir(DRM_ROOT)?.collect::<Result<_, _>>()?;
    let mut cards = Vec::new();
    let mut connectors = Vec::new();

    for entry in &entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_card_name(&name) {
            continue;
        }
        let device = entry.path().join("device");
        let pci_address = std::fs::canonicalize(&device)
            .ok()
            .and_then(|path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            })
            .unwrap_or_default();
        let node = Path::new(DEV_ROOT).join(&name);
        cards.push(Card {
            name,
            pci_address,
            driver: super::pci::driver_of(&device)
                .inspect_err(|error| {
                    log::warn!(
                        "drm: driver binding unreadable for {}: {error}",
                        device.display()
                    )
                })
                .ok(),
            node_present: node.exists(),
            node,
        });
    }

    for entry in &entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some((card, connector_type)) = name.split_once('-') else {
            continue;
        };
        if !cards.iter().any(|candidate| candidate.name == card) {
            continue;
        }
        let state = match read_trimmed(&entry.path().join("status"))?.as_deref() {
            Some("connected") => ConnectorState::Connected,
            Some("disconnected") => ConnectorState::Disconnected,
            _ => ConnectorState::Unknown,
        };
        connectors.push(Connector {
            kind: classify(connector_type),
            enabled: read_trimmed(&entry.path().join("enabled"))?.map(|value| value == "enabled"),
            name: name.clone(),
            card: card.to_string(),
            state,
        });
    }

    cards.sort_by(|left, right| left.name.cmp(&right.name));
    connectors.sort_by(|left, right| left.name.cmp(&right.name));
    Ok((cards, connectors))
}

/// Device nodes that exist right now, used to judge a compositor pin as dead.
pub fn present_nodes() -> std::io::Result<Vec<String>> {
    let (cards, _) = topology()?;
    Ok(cards
        .into_iter()
        .filter(|card| card.node_present)
        .map(|card| card.node.to_string_lossy().into_owned())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connector_types_classify_by_documented_identifier() {
        assert_eq!(classify("eDP-1"), ConnectorKind::Internal);
        assert_eq!(classify("LVDS-1"), ConnectorKind::Internal);
        assert_eq!(classify("DSI-1"), ConnectorKind::Internal);
        assert_eq!(classify("HDMI-A-1"), ConnectorKind::Hdmi);
        // USB-C alternate mode arrives as a DisplayPort connector.
        assert_eq!(classify("DP-2"), ConnectorKind::DisplayPort);
        assert_eq!(classify("Writeback-1"), ConnectorKind::Other);
    }

    #[test]
    fn card_names_require_a_numeric_suffix() {
        assert!(is_card_name("card0"));
        assert!(is_card_name("card12"));
        assert!(!is_card_name("card"));
        assert!(!is_card_name("card1-HDMI-A-1"));
        assert!(!is_card_name("renderD128"));
    }
}
