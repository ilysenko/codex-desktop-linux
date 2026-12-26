//! `codex-skydive-linux`: the Skydive helper and the commands that reach it.

use anyhow::{Result, bail};
use skydive::core::{self, Event};
use skydive::desktop::{Bus, survey};
use skydive::sockets::{self, Seat};
use skydive::ui;

const USAGE: &str = "usage:
  codex-skydive-linux run [--background]   the Skydive helper (started by ChatGPT Community)
  codex-skydive-linux toggle|open|hide     show, focus or hide the composer (starts the helper if needed)
  codex-skydive-linux voice                switch between voice and typing
  codex-skydive-linux stop                 stop the task
  codex-skydive-linux pause                pause the model, or resume it
  codex-skydive-linux continue             go on: a review now, the model after you took over or paused it
  codex-skydive-linux submit TEXT          send a typed request
  codex-skydive-linux settings|status|quit";

fn main() -> Result<()> {
    // SAFETY: the first thing the process does, before any thread.
    unsafe { skydive::media::capture::gl_without_display() };
    skydive::clock::start();
    let mut args = std::env::args().skip(1);
    let verb = args.next().unwrap_or_default();
    match verb.as_str() {
        "run" => run((args.next().as_deref() != Some("--background")).then(|| "open".into())),
        "toggle" | "open" => {
            // The token of the key press that ran this command lets the
            // desktop give the composer the keyboard.
            let token = ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"]
                .into_iter()
                .find_map(|name| std::env::var(name).ok().filter(|token| !token.is_empty()));
            let line = match token {
                Some(token) => format!("{verb} {token}"),
                None => verb,
            };
            match sockets::request(&line) {
                Ok(reply) => println!("{reply}"),
                // Nobody is running: this process becomes the helper.
                Err(_) => run(Some(line))?,
            }
            Ok(())
        }
        "status" => {
            match sockets::request("status") {
                Ok(reply) => println!("{reply}"),
                Err(_) => println!("{}", look()?),
            }
            Ok(())
        }
        "hide" | "voice" | "stop" | "pause" | "continue" | "settings" | "quit" | "submit" => {
            let rest: Vec<String> = args.collect();
            let line = if rest.is_empty() {
                verb
            } else {
                format!("{verb} {}", rest.join(" "))
            };
            match sockets::request(&line) {
                Ok(reply) => println!("{reply}"),
                Err(_) => bail!("Skydive is not running"),
            }
            Ok(())
        }
        _ => bail!("{USAGE}"),
    }
}

/// What this desktop offers, looked at from here: there is no helper to ask.
fn look() -> Result<serde_json::Value> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let survey = runtime.block_on(async {
        let bus = Bus::session().await.ok();
        survey(bus.as_ref()).await
    });
    let mut report = survey.report();
    report["helper"] = serde_json::Value::Null;
    Ok(report)
}

/// Be the helper: the core on its thread, the surfaces on this one. `first`
/// is the command this process was started for.
fn run(first: Option<String>) -> Result<()> {
    let chatgpt = sockets::chatgpt_socket();
    let Some(seat) = Seat::take()? else {
        // Another helper has the desktop: pass on what this one came with.
        if let Some((path, token)) = chatgpt {
            sockets::request_starting(&format!("attach {path} {token}"))?;
        }
        if let Some(line) = first {
            println!("{}", sockets::request_starting(&line)?);
        }
        return Ok(());
    };
    let core = core::start(seat, first, chatgpt);
    // The surfaces start once the desktop has something to make them of,
    // and end with the core or with the display.
    let drawn = match core.surfaces.recv() {
        Ok(surfaces) => {
            let events = core.events.clone();
            ui::run(surfaces, core.snapshots, move |action| {
                let _ = events.send(Event::Ui(action));
            })
        }
        Err(_) => Ok(()),
    };
    // Without a display, or a way to draw on it, there is nothing to help
    // with: stop what runs and go. The next `toggle` starts a helper for
    // the display there is then.
    let _ = core.events.send(Event::Quit);
    let _ = core.thread.join();
    drawn
}
