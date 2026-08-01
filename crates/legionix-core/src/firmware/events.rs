//! Normalized firmware-event source shared by Legionix processes.
//!
//! The kernel driver exposes raw WMI activity as a sysfs notification. This
//! module is the only layer that consumes that ABI: every wakeup is converted
//! into a complete authoritative hardware snapshot before being published to
//! application subscribers.

use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    os::fd::AsRawFd,
    path::PathBuf,
};

use crate::{Error, Result, profile::ProfileInterface, sensors};

#[derive(Debug, Clone, serde::Serialize)]
pub struct FirmwareEvent {
    pub kind: &'static str,
    pub profile: Option<String>,
    pub state: sensors::Snapshot,
}

impl FirmwareEvent {
    pub fn platform_profile(&self) -> Option<&str> {
        self.profile.as_deref()
    }
}

pub struct EventSource {
    file: File,
    node: PathBuf,
}

impl EventSource {
    pub fn open() -> Result<Self> {
        let interface = ProfileInterface::discover()?;
        let node = interface.node().to_path_buf();
        let file = File::open(&node).map_err(|source| Error::Read {
            path: node.clone(),
            source,
        })?;
        Ok(Self { file, node })
    }

    /// Block until the driver emits its next firmware notification, then
    /// normalize it into one internal Legionix event. Raw WMI details never
    /// escape this module.
    pub fn wait_next(&mut self) -> Result<FirmwareEvent> {
        let mut descriptor = libc::pollfd {
            fd: self.file.as_raw_fd(),
            events: libc::POLLPRI | libc::POLLERR,
            revents: 0,
        };
        loop {
            // SAFETY: descriptor references the live file owned by self.
            let ready = unsafe { libc::poll(&mut descriptor, 1, -1) };
            if ready < 0 {
                let source = std::io::Error::last_os_error();
                if source.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(Error::Read {
                    path: self.node.clone(),
                    source,
                });
            }
            if descriptor.revents & (libc::POLLPRI | libc::POLLERR) != 0 {
                break;
            }
            descriptor.revents = 0;
        }
        self.file
            .seek(SeekFrom::Start(0))
            .map_err(|source| Error::Read {
                path: self.node.clone(),
                source,
            })?;
        let mut profile = String::new();
        self.file
            .read_to_string(&mut profile)
            .map_err(|source| Error::Read {
                path: self.node.clone(),
                source,
            })?;
        let profile = (!profile.trim().is_empty() && profile.trim() != "?")
            .then(|| profile.trim().to_owned());
        let state = sensors::snapshot()?;
        Ok(FirmwareEvent {
            kind: "firmware-state-changed",
            profile,
            state,
        })
    }
}
