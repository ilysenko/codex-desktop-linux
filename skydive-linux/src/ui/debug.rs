//! The developer's debug panel, in the overlay's corner.

use gpui::{FontWeight, SharedString, div, prelude::*, px, rgba};

use super::pill::{DIM, TEXT};
use crate::state::{DebugKind, DebugLine, DebugMark, DebugPanel};

/// The debug panel: what the model sent and what came of it, the newest
/// at the bottom, in the bottom-right corner.
pub fn debug_panel(panel: &DebugPanel) -> impl IntoElement {
    let lines = &panel.lines;
    let row = |line: &DebugLine| {
        let (who, color) = match line.kind {
            DebugKind::User => ("you", 0x9fd3ffff),
            DebugKind::Model => ("model", TEXT),
            DebugKind::Server => ("server", 0xc9b6ffff),
            DebugKind::Session => ("skydive", 0xf4f6ffa0),
        };
        let (mark, mark_color) = match line.mark {
            None => (String::new(), DIM),
            Some(DebugMark::Running) => ("…".into(), DIM),
            Some(DebugMark::Ended("succeeded", _)) => ("✓".into(), 0x32c276ff),
            Some(DebugMark::Ended("failed", code)) => {
                (format!("✗ {}", code.unwrap_or_default()), 0xff5148ff)
            }
            Some(DebugMark::Ended(status, code)) => {
                (format!("{status} {}", code.unwrap_or_default()), 0xff9230ff)
            }
        };
        let text = if line.repeats > 1 {
            format!("{} ×{}", line.text, line.repeats)
        } else {
            line.text.clone()
        };
        div()
            .w_full()
            .flex()
            .gap(px(8.))
            .child(
                div()
                    .w(px(42.))
                    .flex_none()
                    .text_right()
                    .text_color(rgba(DIM))
                    .child(SharedString::from(format!("{:.1}", line.seconds))),
            )
            .child(
                div()
                    .w(px(50.))
                    .flex_none()
                    .text_color(rgba(DIM))
                    .child(who),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .text_color(rgba(color))
                    .child(SharedString::from(text)),
            )
            .when(!mark.is_empty(), |row| {
                row.child(
                    div()
                        .flex_none()
                        .text_color(rgba(mark_color))
                        .child(SharedString::from(mark)),
                )
            })
    };
    div()
        .absolute()
        .right(px(16.))
        .bottom(px(16.))
        .w(px(520.))
        .p(px(10.))
        .rounded(px(10.))
        .bg(rgba(0x0e1018e0))
        .border_1()
        .border_color(rgba(0xffffff30))
        .flex()
        .flex_col()
        .gap(px(2.))
        .text_size(px(12.))
        .line_height(px(16.))
        .child(
            div()
                .pb(px(4.))
                .text_color(rgba(DIM))
                .font_weight(FontWeight::SEMIBOLD)
                .child("Skydive debug"),
        )
        // The connection, figure by figure; a figure that explains a slow
        // or silent model is orange.
        .when(!panel.link.is_empty(), |block| {
            block.child(
                div()
                    .pb(px(6.))
                    .mb(px(4.))
                    .border_b_1()
                    .border_color(rgba(0xffffff20))
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .children(panel.link.iter().map(|line| {
                        div()
                            .truncate()
                            .text_color(rgba(if line.warn { 0xff9230ff } else { 0x9fe3c0ff }))
                            .child(SharedString::from(line.text.clone()))
                    })),
            )
        })
        // What the model's keyboard holds: nothing, once a command is over.
        .when_some(panel.keys.clone(), |block, keys| {
            block.child(
                div()
                    .pb(px(4.))
                    .mb(px(4.))
                    .border_b_1()
                    .border_color(rgba(0xffffff20))
                    .truncate()
                    .text_color(rgba(if keys.contains("holds") {
                        0xffd23cff
                    } else {
                        0x9fe3c0ff
                    }))
                    .child(SharedString::from(keys)),
            )
        })
        .when(lines.is_empty(), |panel| {
            panel.child(
                div()
                    .text_color(rgba(DIM))
                    .child("Nothing yet: start a task to see what the model does."),
            )
        })
        .children(lines.iter().map(row))
}
