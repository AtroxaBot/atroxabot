//! A lead at work for real: the app itself, its window never shown, with the installed Claude Code behind
//! it and a small project to work on. What a user would click is clicked for them. It uses the owner's
//! Claude usage, a few cents of it, and takes some minutes:
//! `USERPROFILE=<an empty folder> CLAUDE_CONFIG_DIR=<the account's> ATROXABOT_LEAD=<a git repository> \
//!  cargo test -p atroxabot a_lead_at_work_for_real -- --ignored --nocapture`
//! With `ATROXABOT_LEAD_FIRST` the user first has that done in a session of their own, and with
//! `ATROXABOT_LEAD_CAREFUL` the agent asks before whatever changes something. `ATROXABOT_LEAD_ASK` may hold
//! several messages with `---` between them: each is sent once nothing goes on any more.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use atroxabot_core::{Agent, Autonomy, Notifications};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::platform::windows::EventLoopBuilderExtWindows as _;
use winit::window::WindowId;

use super::{App, WorkerEvent};

/// How long it may take in all.
const PATIENCE: Duration = Duration::from_mins(9);

/// What the user asks for, unless `ATROXABOT_LEAD_ASK` says something else.
const ASK: &str = "Two things, a session for each. First: greet.py should greet the name it is given on the command \
    line, and still say Hello, world! without one. Second: write a README.md of a few lines on how to run it. I want to \
    choose its language myself, English or Dutch, so have that session ask me with its question tool before it writes, \
    and leave that question to me. Check both when they are done, then tell me in a few lines.";

struct Run {
    app: Option<App>,
    proxy: EventLoopProxy<WorkerEvent>,
    project: String,
    asks: VecDeque<String>,
    /// What the user has done in a session of their own before that.
    first: Option<String>,
    began: Instant,
    /// Since when nothing goes on.
    still: Option<Instant>,
}

impl Run {
    /// Does what the user would do now, and says whether all is done.
    fn step(&mut self, app: &mut App) -> bool {
        let mut actions = Vec::new();
        if let Some(did) = app.shell.live_step(&mut actions) {
            println!("[{:>3} s] {did}", self.began.elapsed().as_secs());
            app.apply(std::mem::take(&mut actions));
        }
        let rests = self.still.is_some_and(|since| since.elapsed() > Duration::from_secs(4));
        if rests || self.first.is_some() {
            if self.began.elapsed() < Duration::from_secs(5) || app.shell.live_works() {
                return false;
            }
            if let Some(first) = self.first.take() {
                app.shell.live_first(&self.project, &first, &mut actions);
                app.apply(actions);
                return false;
            }
            let Some(words) = self.asks.pop_front() else { return true };
            println!("[{:>3} s] the user: {words}", self.began.elapsed().as_secs());
            app.shell.live_begin(&self.project, &words, &mut actions);
        }
        app.apply(actions);
        if app.shell.live_works() {
            self.still = None;
        } else {
            self.still.get_or_insert_with(Instant::now);
        }
        false
    }
}

impl ApplicationHandler<WorkerEvent> for Run {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.app.is_some() {
            return;
        }
        let mut app = App::new(event_loop, self.proxy.clone()).expect("the app");
        app.shell.config.notifications = Notifications { off: true, no_flash: true, ..Notifications::default() };
        let scout = Agent { model: std::env::var("ATROXABOT_LEAD_MODEL").unwrap_or_default(), ..Agent::new("Scout") };
        let careful = std::env::var_os("ATROXABOT_LEAD_CAREFUL").is_some();
        app.shell.live_agent(Agent { autonomy: if careful { Autonomy::Ask } else { scout.autonomy }, ..scout });
        self.app = Some(app);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: WorkerEvent) {
        if let Some(app) = &mut self.app {
            app.worker_event(event_loop, event);
        }
    }

    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(200)));
        let Some(mut app) = self.app.take().filter(|_| !event_loop.exiting()) else { return };
        app.settle();
        let done = self.step(&mut app);
        if done || self.began.elapsed() > PATIENCE {
            println!("{}", app.shell.live_report());
            println!("{} after {} s", if done { "Done" } else { "OUT OF TIME" }, self.began.elapsed().as_secs());
            event_loop.exit();
        }
        self.app = Some(app);
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        self.app = None;
    }
}

#[test]
#[ignore = "starts the real Claude Code binary and uses the owner's Claude usage"]
fn a_lead_at_work_for_real() {
    let Ok(project) = std::env::var("ATROXABOT_LEAD") else { return };
    let home = std::env::home_dir().expect("a home");
    assert!(!home.join(".atroxabot").join("agents").exists(), "this is a home somebody uses: {}", home.display());
    let event_loop = EventLoop::<WorkerEvent>::with_user_event().with_any_thread(true).build().expect("an event loop");
    let proxy = event_loop.create_proxy();
    let first = std::env::var("ATROXABOT_LEAD_FIRST").ok();
    let asks = std::env::var("ATROXABOT_LEAD_ASK").unwrap_or_else(|_| ASK.to_owned());
    let asks = asks.split("---").map(|words| words.trim().to_owned()).collect();
    let mut run = Run { app: None, proxy, project, asks, first, began: Instant::now(), still: None };
    event_loop.run_app(&mut run).expect("it runs");
}
