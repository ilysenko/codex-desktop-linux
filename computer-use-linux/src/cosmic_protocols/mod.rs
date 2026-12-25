//! Client bindings for the COSMIC toplevel protocols the COSMIC helper uses.
//!
//! The XML files next to this module come from pop-os/cosmic-protocols at
//! 7410f60f, after the project moved to the MIT license (a2da4818). Each file
//! keeps its own copyright and permission notice. `client_protocol!` is the
//! client half of that project's `wayland_protocol!` macro, also MIT there. The published
//! `cosmic-protocols` 0.2.0 crate predates that change and is GPL-3.0-only,
//! so it is not a dependency.

// The macro below is copied from cosmic-protocols, src/protocol_macro.rs, by
// Victoria Brekenfeld, under src/LICENSE of that project:
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.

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
