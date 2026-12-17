//! Whether the desktop is locked or about to sleep. No input of the
//! model's may reach a lock screen: the RemoteDesktop portal's devices do
//! reach GNOME's and KDE's, and a virtual keyboard types into whatever has
//! the focus, a locker's password field included. And a session does not
//! survive sleep: its capture timing and streams are gone after it (macOS
//! asks to reopen Skydive).
//!
//! What is watched: logind's `PrepareForSleep`; the session's `LockedHint`
//! (GNOME, KDE, and lockers that set it, such as hyprlock); the screen
//! savers' `ActiveChanged` on the session bus (KDE's freedesktop one,
//! GNOME's own). A locker that tells nobody (swaylock started by a key
//! binding) goes unseen.

use anyhow::{Context as _, Result};
use ashpd::zbus;
use futures_util::{Stream, StreamExt};

/// Who says the desktop is locked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Locker {
    /// logind's `LockedHint` for the user's graphical session.
    Session,
    /// A screen saver on the session bus.
    ScreenSaver,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Watched {
    Locked(Locker, bool),
    /// The system goes to sleep (true) or has woken (false).
    Sleep(bool),
}

/// Watch for as long as the returned future runs. Every source that is
/// there is watched; one that is not is left out.
pub async fn serve(session_bus: zbus::Connection, on: impl Fn(Watched) + Clone + 'static) {
    let system = zbus::Connection::system().await.ok();
    let mut sources: Vec<std::pin::Pin<Box<dyn Stream<Item = Watched>>>> = Vec::new();
    if let Some(system) = &system {
        if let Ok(sleep) = signal(
            system,
            "org.freedesktop.login1",
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
            "PrepareForSleep",
        )
        .await
        {
            sources.push(Box::pin(sleep.map(Watched::Sleep)));
        }
        match locked_hint(system).await {
            Ok(hint) => sources.push(Box::pin(
                hint.map(|locked| Watched::Locked(Locker::Session, locked)),
            )),
            Err(err) => eprintln!("skydive: the session's lock state: {err:#}"),
        }
    }
    for (name, path) in [
        (
            "org.freedesktop.ScreenSaver",
            "/org/freedesktop/ScreenSaver",
        ),
        ("org.gnome.ScreenSaver", "/org/gnome/ScreenSaver"),
    ] {
        if let Ok(active) = signal(&session_bus, name, path, name, "ActiveChanged").await {
            sources.push(Box::pin(
                active.map(|active| Watched::Locked(Locker::ScreenSaver, active)),
            ));
        }
    }
    let mut all = futures_util::stream::select_all(sources);
    while let Some(watched) = all.next().await {
        on(watched);
    }
}

/// A signal whose one argument is a boolean.
async fn signal(
    bus: &zbus::Connection,
    destination: &'static str,
    path: &'static str,
    interface: &'static str,
    member: &'static str,
) -> Result<impl Stream<Item = bool> + use<>> {
    let proxy = zbus::Proxy::new(bus, destination, path, interface).await?;
    let signals = proxy.receive_signal(member).await?;
    Ok(signals.filter_map(|message| async move { message.body().deserialize::<bool>().ok() }))
}

/// The user's graphical session's `LockedHint`, now and on every change.
/// A user service is in no session itself: the session is the user's
/// `Display` one.
async fn locked_hint(bus: &zbus::Connection) -> Result<impl Stream<Item = bool> + use<>> {
    let user = zbus::Proxy::new(
        bus,
        "org.freedesktop.login1",
        "/org/freedesktop/login1/user/self",
        "org.freedesktop.login1.User",
    )
    .await?;
    let (_, display): (String, zbus::OwnedObjectPath) = user
        .get_property("Display")
        .await
        .context("logind names no graphical session for this user")?;
    let session = zbus::Proxy::new(
        bus,
        "org.freedesktop.login1",
        display,
        "org.freedesktop.login1.Session",
    )
    .await?;
    let now: bool = session.get_property("LockedHint").await?;
    let changes = session
        .receive_property_changed::<bool>("LockedHint")
        .await
        .filter_map(|change| async move { change.get().await.ok() });
    Ok(futures_util::stream::once(async move { now }).chain(changes))
}
