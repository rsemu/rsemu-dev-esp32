//! What the integration tests share: the catalog they build the ESP32 boards
//! from, under the names the rsemu umbrella crate gives it.
//!
//! These files came from rsemu's `tests/`, where `rsemu::machine::catalog`
//! composed every family in the build. Here the catalog is the families an
//! ESP32 or ESP32-S3 board names: this crate, the Xtensa core, the bus
//! fabrics, the SPI flash and PSRAM, the ST7789 panel, the keypad, camera,
//! PMIC and I2C register files, and the S3's USB OTG controller
//! (dev-dependencies at the versions the crate itself asks for). `machine`
//! and `host` below are rsemu-core's modules with that catalog and the panel
//! capture added, so a moved file changes its `rsemu::` prefix and nothing
//! else.

// Every test binary includes this module and each uses a different part.
#![allow(dead_code, unused_imports, unreachable_pub)]

/// rsemu-core's `machine` module, plus [`catalog`](machine::catalog).
pub mod machine {
    pub use rsemu_core::machine::*;

    /// The composed catalog: the free functions rsemu's
    /// `machine::catalog` has, over the families this crate's tests need.
    pub mod catalog {
        use rsemu_core::Registry;
        use rsemu_core::Result;
        use rsemu_core::machine::{
            Bindings, BuildOptions, Catalog, CatalogEntry, ClassTable, Includes,
        };

        /// Every family an ESP32 or ESP32-S3 board names.
        ///
        /// # Errors
        ///
        /// If two families claim the same class.
        pub fn compose() -> Result<Catalog> {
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

        fn composed() -> Catalog {
            compose().expect("this build's families compose")
        }

        /// The device classes the families register.
        pub fn registry() -> Result<Registry> {
            Ok(compose()?.registry().clone())
        }

        /// The families' bindings.
        pub fn bindings() -> Result<Bindings> {
            Ok(compose()?.bindings().clone())
        }

        /// The validator's class table.
        pub fn classes() -> ClassTable {
            composed().classes().clone()
        }

        /// Every description the families ship, as an `include` table.
        pub fn includes() -> Includes {
            composed().includes()
        }

        /// Build options wired to the families' classes, bindings, shipped
        /// descriptions and snapshot migrations.
        pub fn build_options() -> Result<BuildOptions> {
            Ok(compose()?.build_options())
        }

        /// Every board the families ship.
        pub fn machines() -> Vec<&'static CatalogEntry> {
            composed().machines().to_vec()
        }

        /// One shipped board by name, with or without its `.machine` suffix.
        pub fn machine(name: &str) -> Option<&'static CatalogEntry> {
            compose().ok()?.machine(name)
        }
    }
}

/// rsemu-core's `host` seams, plus [`panel`](host::display::panel).
pub mod host {
    pub use rsemu_core::host::*;

    /// rsemu-core's display seam, plus the panel capture.
    pub mod display {
        pub use rsemu_core::host::display::*;

        /// Getting a host a scanout out of a described machine's panel.
        pub mod panel {
            pub use rsemu_dev_display::lcd::panel_display::PanelScanout;

            /// The interception that keeps a handle on every panel built.
            pub mod capture {
                use rsemu_core::Result;
                use rsemu_core::machine::BuildOptions;
                pub use rsemu_dev_display::lcd::panel_display::capture::{
                    CAPTURE_NAME, classes, install_classes, take,
                };

                /// Replace every panel class's constructor in `options`
                /// with one that keeps a handle.
                ///
                /// # Errors
                ///
                /// If something else already claimed the capture table.
                pub fn install(options: &mut BuildOptions) -> Result<()> {
                    install_classes(options, &classes())
                }
            }
        }
    }
}
