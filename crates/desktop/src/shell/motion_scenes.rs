//! What moves, drawn on its way (`snapshot.rs` draws what stands still): an agent that folds as another opens,
//! a row that is carried, steps that open and fold, the message box on its way down. Each is a little film of
//! frames a sixtieth of a second long, of which a few are saved.
//!
//! `ATROXABOT_SNAPSHOTS=<folder> cargo test -p atroxabot snapshots_of_motion -- --ignored`

use std::path::PathBuf;

use atroxabot_core::{AgentEvent, ToolUse};

use super::snapshot::{asked_for, pixel_size, scale, shell, write_png};
use super::{Shell, thread::Thread};
use crate::gpu::Offscreen;
use crate::image::ImageAtlas;
use crate::paint::{Painter, Rect};
use crate::text::{Fonts, GlyphAtlas};
use crate::theme::Scheme;
use crate::ui::Ui;

/// What happens in a film before the frame of that number is drawn.
type Script = Box<dyn Fn(usize, &mut Shell, &mut Ui)>;

/// The frame at which something first happens: what is on screen has come to rest by then.
const START: usize = 40;

/// `events` as the engine says them of the open session, with the agent at work.
fn heard(shell: &mut Shell, events: Vec<AgentEvent>) {
    let Some(thread) = shell.thread_mut() else { return };
    for event in events {
        thread.session.apply(&event);
        thread.heard(&event);
    }
}

fn call(id: &str, name: &str, input: &str) -> AgentEvent {
    AgentEvent::ToolCall(ToolUse { id: id.into(), name: name.into(), input: input.into(), ..ToolUse::default() })
}

fn answered(id: &str) -> AgentEvent {
    AgentEvent::ToolResult { id: id.into(), output: "ok".into(), is_error: false }
}

/// A turn that reads its way into the tokenizer, `steps` calls long: each in a reply of its own.
fn turn(steps: usize) -> Vec<AgentEvent> {
    let calls = [
        ("Read", r#"{"file_path":"src/tokenizer.rs"}"#),
        ("Bash", r#"{"command":"cargo test tokenizer"}"#),
        ("Grep", r#"{"pattern":"fn peek"}"#),
        ("Edit", r#"{"file_path":"src/tokenizer.rs","old_string":"a","new_string":"b\nc"}"#),
        ("Bash", r#"{"command":"cargo clippy --workspace --all-targets"}"#),
    ];
    let mut events = Vec::new();
    for step in 0..steps {
        let (name, input) = calls[step % calls.len()];
        let id = format!("step-{step}");
        events.extend([AgentEvent::ReplyStarted, AgentEvent::Thinking("Next.".into()), call(&id, name, input)]);
        if step + 1 < steps {
            events.push(answered(&id));
        }
    }
    events
}

/// The open session with a message of the user's, `steps` calls into the turn that answers it.
fn at_work(steps: usize) -> Shell {
    let mut shell = shell();
    if let Some(thread) = shell.thread_mut() {
        thread.session.prompt("Now do the same for the string reader.", "");
        thread.busy = true;
        thread.touch();
    }
    heard(&mut shell, turn(steps));
    shell
}

/// Every film: its name, the app it begins with, what happens in it, and which of its frames are kept.
fn films() -> Vec<(&'static str, Shell, Script, &'static [usize])> {
    let chooses: Script = Box::new(|frame, shell, _| {
        if frame == START {
            let other = shell.agents[1].id.clone();
            shell.select_agent(&other, &mut Vec::new());
        }
    });
    let carries = |from: (f32, f32), by: f32| -> Script {
        Box::new(move |frame, _, ui| {
            if frame == START {
                ui.mouse = from;
                ui.press(1.0);
            }
            if (START..START + 12).contains(&frame) {
                ui.mouse.1 = from.1 + by * (frame - START) as f32 / 11.0;
            }
            if frame == START + 40 {
                (ui.down, ui.released) = (false, true);
            }
        })
    };
    // One that is not open, held over the agent under it until that opens, and let go between its sessions.
    let gives_held: Script = Box::new(|frame, _, ui| {
        if frame == START {
            ui.mouse = (120.0, 228.0);
            ui.press(1.0);
        }
        if (START..START + 12).contains(&frame) {
            ui.mouse.1 = 228.0 + 54.0 * (frame - START) as f32 / 11.0;
        }
        if (START + 50..START + 62).contains(&frame) {
            ui.mouse.1 = 282.0 + 112.0 * (frame - START - 50) as f32 / 11.0;
        }
        if frame == START + 70 {
            (ui.down, ui.released) = (false, true);
        }
    });
    let next: Script = Box::new(|frame, shell, _| {
        if frame == START {
            heard(
                shell,
                vec![answered("step-1"), AgentEvent::ReplyStarted, call("late", "Read", "{\"file_path\":\"a.rs\"}")],
            );
        }
    });
    let opens: Script = Box::new(|frame, shell, ui| {
        if frame == START {
            shell.thread_mut().expect("an open session").turn_steps(ui);
        }
    });
    let says: Script = Box::new(|frame, shell, _| {
        if frame == START {
            heard(
                shell,
                vec![AgentEvent::Text("The string reader has the same mistake: it skips one character.".into())],
            );
        }
    });
    let sends: Script = Box::new(|frame, shell, _| {
        if frame == START {
            shell.send("Make the tokenizer test pass", false, Vec::new(), &mut Vec::new());
            if let Some(thread) = shell.thread_mut() {
                thread.started = None;
            }
        }
    });
    let mut fresh = shell();
    fresh.current = None;
    vec![
        ("motion-agents", shell(), chooses, &[41, 45, 50, 70]),
        ("motion-agent-carried", shell(), carries((120.0, 100.0), 90.0), &[44, 70, 84, 110]),
        ("motion-session-carried", shell(), carries((120.0, 198.0), 34.0), &[45, 70, 84]),
        ("motion-session-given", shell(), carries((120.0, 198.0), 90.0), &[50, 60, 78, 82, 86, 100]),
        ("motion-session-given-held", shell(), gives_held, &[62, 72, 100, 112, 116, 122, 150]),
        ("motion-session-kept", at_work(2), carries((120.0, 198.0), 90.0), &[60, 82, 110]),
        ("motion-steps-begin", at_work(2), next, &[39, 41, 45, 70]),
        ("motion-steps-live", at_work(9), Box::new(|_, _, _| {}), &[39]),
        ("motion-steps-open", at_work(9), opens, &[43, 47, 80]),
        ("motion-steps-end", at_work(9), says, &[41, 45, 70]),
        ("motion-start", fresh, sends, &[39, 42, 47, 70]),
    ]
}

/// A run opened at the end of the page grows downwards: its line stays where the user clicked it, rather than
/// leaving with the end of the conversation, which is followed again once the run is folded.
#[test]
fn the_line_of_a_run_that_opens_stays_in_sight() {
    let mut shell = at_work(40);
    heard(&mut shell, vec![answered("step-39"), AgentEvent::Text("Done.".into())]);
    if let Some(thread) = shell.thread_mut() {
        thread.busy = false;
        thread.touch();
    }
    let mut ui = Ui::default();
    (ui.focused, ui.mouse) = (true, (-1.0, -1.0));
    let paints = |shell: &mut Shell, ui: &mut Ui, frames: usize| {
        let fonts = Fonts::load();
        let (mut atlas, mut images) = (GlyphAtlas::default(), ImageAtlas::default());
        let view = Rect::new(0.0, 0.0, 1440.0, 900.0);
        for _ in 0..frames {
            let mut instances = Vec::new();
            ui.begin(1.0 / 60.0, 1.0);
            let palette = Scheme::Black.palette();
            let mut p = Painter::new(&fonts, (&mut atlas, &mut images), &mut instances, 1.0, view, palette);
            shell.draw(&mut p, ui, view, Scheme::Black, &mut Vec::new());
            ui.end();
        }
    };
    paints(&mut shell, &mut ui, 90);
    // The first reply of the turn begins with the line; the conversation, under the title bar and the header.
    let line = |shell: &Shell| shell.thread().map_or(0.0, |thread| thread.top_of(3));
    let start = crate::theme::TITLE_HEIGHT + crate::theme::HEADER_HEIGHT;
    let click = |shell: &mut Shell, ui: &mut Ui, at: f32| {
        ui.mouse = (560.0, start + line(shell) + 11.0);
        ui.press(at);
        paints(shell, ui, 1);
        (ui.down, ui.released) = (false, true);
        paints(shell, ui, 90);
    };
    assert!(shell.thread().is_some_and(|thread| thread.follow));
    let tall = |shell: &Shell| shell.thread().map_or(0.0, |thread| thread.top_of(43) - thread.top_of(3));
    let folded = tall(&shell);
    click(&mut shell, &mut ui, 1.0);
    // Eighty rows are more than the page holds: the line is at its top, and the end is out of sight.
    assert!(tall(&shell) > folded + 80.0 * 28.0 - 1.0, "{} of {folded}", tall(&shell));
    assert!((0.0..60.0).contains(&line(&shell)), "the line stands at {}", line(&shell));
    assert!(shell.thread().is_some_and(|thread| !thread.follow), "nothing that comes pulls the page away");
    click(&mut shell, &mut ui, 3.0);
    assert!((tall(&shell) - folded).abs() < 0.01);
    assert!(shell.thread().is_some_and(|thread| thread.follow), "and it follows the newest again");
}

/// Draws the films, a few frames of each, in every theme.
#[test]
#[ignore = "draws on the GPU; run by hand to look at what moves"]
fn snapshots_of_motion() {
    let Some(dir) = std::env::var_os("ATROXABOT_SNAPSHOTS").map(PathBuf::from) else { return };
    let Some(mut gpu) = Offscreen::new() else { return };
    std::fs::create_dir_all(&dir).expect("snapshot folder");
    let fonts = Fonts::load();
    for scheme in Scheme::ALL.into_iter().filter(|scheme| asked_for("ATROXABOT_SNAPSHOT_THEMES", scheme.key())) {
        for (name, mut shell, script, kept) in films() {
            if !asked_for("ATROXABOT_SNAPSHOT_SCENES", name) {
                continue;
            }
            for thread in shell.threads.values_mut() {
                let thread: &mut Thread = thread;
                thread.started = None;
            }
            let (mut atlas, mut images) = (GlyphAtlas::default(), ImageAtlas::default());
            let mut ui = Ui::default();
            (ui.focused, ui.mouse) = (true, (-1.0, -1.0));
            let (width, height) = pixel_size();
            let view = Rect::new(0.0, 0.0, width as f32 / scale(), height as f32 / scale());
            let palette = scheme.palette();
            for frame in 0..=*kept.last().expect("a film keeps a frame") {
                script(frame, &mut shell, &mut ui);
                let mut instances = Vec::new();
                ui.begin(1.0 / 60.0, 10.0 + frame as f32 / 60.0);
                let mut p = Painter::new(&fonts, (&mut atlas, &mut images), &mut instances, scale(), view, palette);
                shell.draw(&mut p, &mut ui, view, scheme, &mut Vec::new());
                crate::titlebar::draw(&mut p, &mut ui, view, false);
                ui.end();
                if kept.contains(&frame) {
                    let uploads = (&mut atlas.uploads, &mut images.uploads);
                    let pixels = gpu.render(pixel_size(), &instances, uploads, scale(), palette.panel);
                    write_png(&dir.join(format!("{name}-{frame}-{}.png", scheme.key())), pixel_size(), &pixels);
                }
            }
        }
    }
}
