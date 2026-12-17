//! Whether the user is giving input, from the compositor's idle notifier
//! (`ext_idle_notifier_v1`), on the hands' Wayland connection.
//!
//! The notifier cannot tell whose input it saw: the hands compare its
//! events with the time of their own.

use anyhow::{Result, anyhow};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop};
use wayland_protocols::ext::idle_notify::v1::client::ext_idle_notification_v1::{
    self, ExtIdleNotificationV1,
};
use wayland_protocols::ext::idle_notify::v1::client::ext_idle_notifier_v1::ExtIdleNotifierV1;

use crate::takeover::SeatWitness;

/// No input for this long and the seat counts as idle.
pub const IDLE_AFTER_MS: u32 = 150;

#[derive(Default)]
struct Seat {
    /// The seat has had input since it last idled.
    active: bool,
    /// The notifier said the seat idled, and nothing since.
    idle: bool,
    /// A `resumed` not looked at yet.
    resumed: bool,
}

pub struct Idle {
    queue: EventQueue<Seat>,
    seat: Seat,
    notification: ExtIdleNotificationV1,
    /// The notifier ignores idle inhibitors, so "not idle" means input is
    /// arriving, and not that a video is playing.
    level: bool,
}

impl Idle {
    /// None where the compositor has no idle notifier (GNOME).
    pub fn watch(connection: &Connection) -> Option<Self> {
        let (globals, queue) = registry_queue_init::<Seat>(connection).ok()?;
        let handle = queue.handle();
        let notifier: ExtIdleNotifierV1 = globals.bind(&handle, 1..=2, ()).ok()?;
        let seat: wl_seat::WlSeat = globals.bind(&handle, 1..=1, ()).ok()?;
        let level = notifier.version() >= 2;
        let notification = if level {
            notifier.get_input_idle_notification(IDLE_AFTER_MS, &seat, &handle, ())
        } else {
            notifier.get_idle_notification(IDLE_AFTER_MS, &seat, &handle, ())
        };
        Some(Self {
            queue,
            seat: Seat::default(),
            notification,
            level,
        })
    }

    /// Take in what arrived. True when input started on an idle seat since
    /// the last call.
    pub fn dispatch(&mut self) -> Result<bool> {
        self.queue
            .dispatch_pending(&mut self.seat)
            .map_err(|err| anyhow!("the idle notifier stopped: {err}"))?;
        Ok(std::mem::take(&mut self.seat.resumed))
    }

    /// What the notifier can tell.
    pub fn witness(&self) -> SeatWitness {
        if self.level {
            SeatWitness::Level
        } else {
            SeatWitness::Edge
        }
    }

    /// Input is arriving now. None where that cannot be told from the
    /// notifier: only the moment input starts is safe to read there.
    pub fn active(&self) -> Option<bool> {
        self.level.then_some(self.seat.active)
    }

    /// The notifier said the seat idled and no input came since: the next
    /// input anybody gives will wake it.
    pub fn idle(&self) -> bool {
        self.level && self.seat.idle
    }
}

impl Drop for Idle {
    fn drop(&mut self) {
        self.notification.destroy();
        let _ = self.queue.flush();
    }
}

impl Dispatch<ExtIdleNotificationV1, ()> for Seat {
    fn event(
        seat: &mut Self,
        _: &ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_idle_notification_v1::Event::Idled => {
                seat.active = false;
                seat.idle = true;
            }
            ext_idle_notification_v1::Event::Resumed => {
                seat.active = true;
                seat.idle = false;
                seat.resumed = true;
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Seat {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(Seat: ignore wl_seat::WlSeat);
delegate_noop!(Seat: ExtIdleNotifierV1);
