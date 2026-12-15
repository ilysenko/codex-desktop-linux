//! Client bindings for the COSMIC toplevel protocols the COSMIC helper uses.
//!
//! The XML files next to this module come from pop-os/cosmic-protocols at
//! 7410f60f, after the project moved to the MIT license (a2da4818). Each file
//! keeps its own copyright and permission notice. `client_protocol!` is the
//! client half of that project's `wayland_protocol!` macro, also MIT there. The published
//! `cosmic-protocols` 0.2.0 crate predates that change and is GPL-3.0-only,
//! so it is not a dependency.

macro_rules! client_protocol {
    ($path:expr, [$($imports:path),*]) => {
        #[allow(dead_code, non_camel_case_types, unused_unsafe, unused_variables)]
        #[allow(non_upper_case_globals, non_snake_case, unused_imports)]
        #[allow(missing_docs, clippy::all)]
        pub mod client {
            use wayland_client;
            use wayland_client::protocol::*;
            $(use $imports::{client::*};)*

            pub mod __interfaces {
                use wayland_client::backend as wayland_backend;
                use wayland_client::protocol::__interfaces::*;
                $(use $imports::{client::__interfaces::*};)*
                wayland_scanner::generate_interfaces!($path);
            }
            use self::__interfaces::*;

            wayland_scanner::generate_client_code!($path);
        }
    };
}

pub mod workspace {
    pub mod v1 {
        client_protocol!("src/cosmic_protocols/cosmic-workspace-unstable-v1.xml", []);
    }
}

pub mod toplevel_info {
    pub mod v1 {
        client_protocol!(
            "src/cosmic_protocols/cosmic-toplevel-info-unstable-v1.xml",
            [
                crate::cosmic_protocols::workspace::v1,
                wayland_protocols::ext::foreign_toplevel_list::v1,
                wayland_protocols::ext::workspace::v1
            ]
        );
    }
}

pub mod toplevel_management {
    pub mod v1 {
        client_protocol!(
            "src/cosmic_protocols/cosmic-toplevel-management-unstable-v1.xml",
            [
                crate::cosmic_protocols::toplevel_info::v1,
                crate::cosmic_protocols::workspace::v1,
                wayland_protocols::ext::workspace::v1
            ]
        );
    }
}
