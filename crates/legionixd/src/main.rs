//! legionixd — system daemon exposing Legion controls on the system D-Bus.
//!
//! Service: `dev.legionix`, object `/dev/legionix`. Read methods are open;
//! write methods require polkit authorization for `dev.legionix.manage`
//! (active local sessions are allowed without a password by the shipped policy).

use zbus::message::Header;
use zbus::{connection, fdo, interface};
use zbus_polkit::policykit1::{AuthorityProxy, CheckAuthorizationFlags, Subject};

use legionix_core::{attributes, preset, profile::ProfileInterface, sensors};

const ACTION_ID: &str = "dev.legionix.manage";

struct Service {
    authority: AuthorityProxy<'static>,
}

impl Service {
    async fn authorize(&self, header: &Header<'_>) -> fdo::Result<()> {
        let subject = Subject::new_for_message_header(header)
            .map_err(|e| fdo::Error::AuthFailed(format!("bad caller: {e}")))?;
        let result = self
            .authority
            .check_authorization(
                &subject,
                ACTION_ID,
                &std::collections::HashMap::new(),
                CheckAuthorizationFlags::AllowUserInteraction.into(),
                "",
            )
            .await
            .map_err(|e| fdo::Error::AuthFailed(format!("polkit unavailable: {e}")))?;
        if result.is_authorized {
            Ok(())
        } else {
            Err(fdo::Error::AccessDenied("not authorized".into()))
        }
    }
}

#[interface(name = "dev.legionix.Manager1")]
impl Service {
    /// Full status as JSON: profile, choices, sensors, tunables.
    fn status(&self) -> fdo::Result<String> {
        let iface = ProfileInterface::discover().map_err(to_fdo)?;
        let value = serde_json::json!({
            "profile": iface.current().map_err(to_fdo)?,
            "choices": iface.choices,
            "sensors": sensors::snapshot().map_err(to_fdo)?,
            "attributes": attributes::list().unwrap_or_default(),
        });
        Ok(value.to_string())
    }

    async fn set_profile(
        &self,
        #[zbus(header)] header: Header<'_>,
        profile: String,
    ) -> fdo::Result<()> {
        self.authorize(&header).await?;
        let iface = ProfileInterface::discover().map_err(to_fdo)?;
        if profile == "custom" {
            let snap = sensors::snapshot().map_err(to_fdo)?;
            if snap.ac_online == Some(false) {
                return Err(fdo::Error::Failed(
                    "custom profile requires AC power".into(),
                ));
            }
        }
        iface.set(&profile).map_err(to_fdo)
    }

    async fn set_attribute(
        &self,
        #[zbus(header)] header: Header<'_>,
        name: String,
        value: i64,
    ) -> fdo::Result<()> {
        self.authorize(&header).await?;
        attributes::set(&name, value).map_err(to_fdo)
    }

    async fn set_battery_conservation(
        &self,
        #[zbus(header)] header: Header<'_>,
        enabled: bool,
    ) -> fdo::Result<()> {
        self.authorize(&header).await?;
        legionix_core::battery::set_conservation(enabled).map_err(to_fdo)
    }

    async fn set_rapid_charge(
        &self,
        #[zbus(header)] header: Header<'_>,
        enabled: bool,
    ) -> fdo::Result<()> {
        self.authorize(&header).await?;
        legionix_core::ideapad::set_rapid_charge(enabled).map_err(to_fdo)
    }

    async fn set_fn_lock(
        &self,
        #[zbus(header)] header: Header<'_>,
        enabled: bool,
    ) -> fdo::Result<()> {
        self.authorize(&header).await?;
        legionix_core::ideapad::set_fn_lock(enabled).map_err(to_fdo)
    }

    async fn set_camera_power(
        &self,
        #[zbus(header)] header: Header<'_>,
        enabled: bool,
    ) -> fdo::Result<()> {
        self.authorize(&header).await?;
        legionix_core::ideapad::set_camera_power(enabled).map_err(to_fdo)
    }

    /// Apply a map of tunables (JSON object: attribute -> value). The platform
    /// profile is switched to `custom` first, as tunables only apply there.
    /// Returns per-attribute outcomes as JSON.
    async fn apply_tunables(
        &self,
        #[zbus(header)] header: Header<'_>,
        tunables_json: String,
    ) -> fdo::Result<String> {
        self.authorize(&header).await?;

        let attrs: std::collections::BTreeMap<String, i64> =
            serde_json::from_str(&tunables_json)
                .map_err(|e| fdo::Error::InvalidArgs(format!("bad tunables JSON: {e}")))?;

        let iface = ProfileInterface::discover().map_err(to_fdo)?;
        if iface.current().map_err(to_fdo)? != "custom" {
            let snap = sensors::snapshot().map_err(to_fdo)?;
            if snap.ac_online == Some(false) {
                return Err(fdo::Error::Failed(
                    "custom profile requires AC power".into(),
                ));
            }
            iface.set("custom").map_err(to_fdo)?;
        }

        let p = preset::Preset {
            name: String::new(),
            attrs,
            fan_table: None,
            fan_full_speed: None,
        };
        let outcomes: Vec<serde_json::Value> = preset::apply(&p)
            .into_iter()
            .map(|o| {
                let (status, detail) = match o.status {
                    preset::ApplyStatus::Applied => ("applied", String::new()),
                    preset::ApplyStatus::Clamped(v) => ("clamped", v.to_string()),
                    preset::ApplyStatus::Unchanged(v) => ("unchanged", v.to_string()),
                    preset::ApplyStatus::Skipped(why) => ("skipped", why),
                    preset::ApplyStatus::Failed(err) => ("failed", err),
                };
                serde_json::json!({
                    "attr": o.attr,
                    "value": o.value,
                    "status": status,
                    "detail": detail,
                })
            })
            .collect();
        Ok(serde_json::Value::Array(outcomes).to_string())
    }
}

fn to_fdo(e: legionix_core::Error) -> fdo::Error {
    fdo::Error::Failed(e.to_string())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Default level is `info`; zbus internals are verbose (they log every
    // method dispatch), so pin them to `warn` unless the user opts in via
    // RUST_LOG.
    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("info,zbus=warn,tracing=warn"),
    )
    .format_timestamp_secs()
    .format_module_path(true)
    .init();

    // acpi_call lets us read true fan RPM from the EC (yogafan floors low speeds
    // on this model). Best-effort: falls back to yogafan if unavailable.
    match std::process::Command::new("modprobe")
        .arg("acpi_call")
        .status()
    {
        Ok(status) if !status.success() => {
            log::info!("modprobe acpi_call exited {status} — fan RPM will fall back to yogafan");
        }
        Err(e) => log::warn!("modprobe acpi_call: spawn failed: {e}"),
        _ => {}
    }

    zbus::block_on(async {
        let connection = connection::Connection::system().await?;
        let authority = AuthorityProxy::new(&connection).await?;

        let _conn = connection::Builder::system()?
            .name("dev.legionix")?
            .serve_at("/dev/legionix", Service { authority })?
            .build()
            .await?;

        log::info!(
            "legionixd v{} serving dev.legionix on the system bus",
            env!("CARGO_PKG_VERSION")
        );
        std::future::pending::<()>().await;
        Ok(())
    })
}
