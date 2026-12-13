//! Board catalog shared by the integration tests.

// Each test binary uses a different subset of the helpers.
#![allow(dead_code)]

pub(crate) mod catalog {
    use rsemu_core::machine::{BuildOptions, Catalog, CatalogEntry};
    use rsemu_core::{Registry, Result};

    /// Every family an ESP32 or ESP32-S3 board names.
    ///
    /// # Errors
    ///
    /// If two families claim the same class.
    fn compose() -> Result<Catalog> {
        let mut c = Catalog::new();
        rsemu_cpu_xtensa::register(&mut c)?;
        rsemu_bus::register(&mut c)?;
        rsemu_dev_storage::register(&mut c)?;
        rsemu_dev_display::register(&mut c)?;
        rsemu_dev_periph::register(&mut c)?;
        rsemu_dev_usb::register(&mut c)?;
        rsemu_dev_esp32::register(&mut c)?;
        Ok(c)
    }

    /// The device classes the families register.
    pub(crate) fn registry() -> Result<Registry> {
        Ok(compose()?.registry().clone())
    }

    /// Build options wired to the families' classes, bindings, shipped
    /// descriptions and snapshot migrations.
    pub(crate) fn build_options() -> Result<BuildOptions> {
        Ok(compose()?.build_options())
    }

    /// One shipped board by name, with or without its `.machine` suffix.
    pub(crate) fn machine(name: &str) -> Option<&'static CatalogEntry> {
        compose().ok()?.machine(name)
    }
}
