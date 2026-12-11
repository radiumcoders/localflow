//! The first-run window, in the look of localflow.radiumcoders.com: pick a
//! speech model (it downloads while you go on), pick what cleans up (Claude
//! Haiku 5.5 with your API key, the recommended one, or localflow's own model
//! on this computer, which downloads either way), allow what macOS asks for,
//! bind the keys (Linux), try a dictation for real, done.
//!
//! It opens instead of the settings until you finish it (`localflow
//! onboarding` opens it again). Leaving the cleanup step saves the settings,
//! so the hotkey already works when you try it.

use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use gpui_kit::component::input::{InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use localflow_core::local::MODEL;
use localflow_core::{Config, Localflow, Secret, config_dir, diagram};
use localflow_speech::models;

use super::jobs::{Job, Jobs, MODEL_KEY, speech_key};
use super::look::{self, Palette, SOFT, SPRING, band, dashes, dot_grid, ghost_button, primary_button, secondary_button, spring};
use super::settings::{after_save, check_cleanup, key_input, key_note, key_row, write_settings};

const WINDOW: (f32, f32) = (760., 564.);
/// The column between the dashed rails.
const COLUMN: f32 = 600.;
/// In the config folder while the onboarding isn't finished (it was saved
/// part way), so it opens again next time.
const MARKER: &str = "onboarding";

/// Nothing set up yet, an onboarding left part way, or settings from an
/// older localflow whose speech or cleanup model this one doesn't have.
pub fn needed() -> bool {
    let dir = config_dir();
    if !dir.join("env").exists() || dir.join(MARKER).exists() {
        return true;
    }
    let cfg = Config::from_env();
    !models::installed(models::resolve(cfg.speech_model.as_deref()).id) || !cfg.local_model_installed()
}

pub fn open(cx: &mut App) -> anyhow::Result<AnyWindowHandle> {
    let size = size(px(WINDOW.0), px(WINDOW.1));
    let options = WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some("Localflow".into()),
            // macOS: the traffic lights sit in the window's own top row.
            appears_transparent: cfg!(target_os = "macos"),
            traffic_light_position: Some(point(px(16.), px(16.))),
        }),
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size, cx))),
        window_min_size: Some(size),
        // A fixed size also makes tiling compositors (Hyprland) float it.
        is_resizable: false,
        app_id: Some("localflow".into()),
        focus: true,
        ..Default::default()
    };
    let (window, _) = gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Onboarding::new(window, cx)))?;
    Ok(window)
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Platform {
    Mac,
    Windows,
    Linux,
}

impl Platform {
    /// This computer's; a debug build can preview another's flow with
    /// LOCALFLOW_PREVIEW_OS=macos|windows|linux.
    fn current() -> Platform {
        if cfg!(debug_assertions) {
            match std::env::var("LOCALFLOW_PREVIEW_OS").as_deref() {
                Ok("macos") => return Platform::Mac,
                Ok("windows") => return Platform::Windows,
                Ok("linux") => return Platform::Linux,
                _ => {}
            }
        }
        if cfg!(target_os = "macos") {
            Platform::Mac
        } else if cfg!(windows) {
            Platform::Windows
        } else {
            Platform::Linux
        }
    }

    fn steps(self) -> &'static [Step] {
        use Step::*;
        match self {
            Platform::Mac => &[Welcome, Speech, Cleanup, Permissions, Try, Done],
            Platform::Windows => &[Welcome, Speech, Cleanup, Try, Done],
            Platform::Linux => &[Welcome, Speech, Cleanup, Keys, Try, Done],
        }
    }

    /// The hotkey, as keycaps: (icon, label, wide).
    fn keys(self) -> &'static [(&'static str, &'static str, bool)] {
        match self {
            Platform::Mac => &[("option", "option", false), ("arrow-big-up", "shift", false), ("", "space", true)],
            Platform::Windows => &[("", "Ctrl", false), ("", "Shift", false), ("", "Space", true)],
            Platform::Linux => &[("", "F9", false)],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Welcome,
    Speech,
    Cleanup,
    Permissions,
    Keys,
    Try,
    Done,
}

impl Step {
    fn label(self) -> &'static str {
        match self {
            Step::Welcome => "Welcome",
            Step::Speech => "Speech",
            Step::Cleanup => "Cleanup",
            Step::Permissions => "Permissions",
            Step::Keys => "Keys",
            Step::Try => "Try it",
            Step::Done => "Done",
        }
    }
}

/// A speech model as the onboarding offers it (the settings list them all).
struct Pick {
    id: &'static str,
    name: &'static str,
    body: &'static str,
}

const PICKS: [Pick; 3] = [
    Pick { id: "base.en", name: "Base", body: "The quickest to load. Good for short notes." },
    Pick { id: "small.en", name: "Small", body: "Fast on any recent computer. Spells names right." },
    Pick { id: "large-v3-turbo", name: "Large", body: "The most accurate. Best with a GPU." },
];

#[derive(Clone, Debug, PartialEq)]
enum Mic {
    Unasked,
    Asking,
    Allowed,
    Failed(String),
}

/// A cleanup with Claude Haiku and `key` (as typed; "" for the saved one), in
/// Jobs: each key's test has its own, so a result is only ever shown under
/// the key it tested, and a new key's test needn't wait for the last one.
fn tested_key(key: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    key.hash(&mut h);
    format!("cleanup-test:{:x}", h.finish())
}

/// This build runs the models on a GPU (Metal, or Vulkan when built with it;
/// the Windows build is CPU only for now).
const GPU_BUILD: bool = cfg!(any(target_os = "macos", feature = "vulkan"));

/// The cleanup model's download: a bar, what it is, how far.
fn job_progress(job: &Job, p: &Palette) -> Div {
    let known = matches!(job, Job::Running(_, total) if *total > 0);
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .text_size(px(13.))
        .text_color(p.dim)
        .child(progress_bar(job.fraction(), p))
        .child(format!("Downloading {}", MODEL.name))
        .when(known, |d| d.child(mono(format!("{}%", (job.fraction() * 100.) as u32), p)))
}

fn me() -> std::path::PathBuf {
    std::env::current_exe().unwrap_or_else(|_| "localflow".into())
}

pub struct Onboarding {
    cfg: Config,
    platform: Platform,
    index: usize,
    /// 1 going forward, -1 going back: where the next step slides in from.
    direction: f32,
    speech: &'static str,
    /// Clean up with Claude Haiku 5.5 (your API key) instead of on this computer.
    haiku: bool,
    /// Your Anthropic API key: typed here, saved to a file of its own.
    anthropic_key: Entity<InputState>,
    /// A key is saved (or set in the environment).
    has_key: bool,
    /// localflow-clean, or the .gguf file the env file names.
    local_model: String,
    mic: Mic,
    accessibility: bool,
    try_field: Entity<TextareaState>,
    focus_try: bool,
    holding: bool,
    /// Something was dictated into the field.
    heard: bool,
    copied: bool,
    error: Option<String>,
}

impl Onboarding {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Onboarding {
        let cfg = Config::from_env();
        // A new install starts on the model that suits this computer.
        let speech = match cfg.speech_model.as_deref() {
            Some(m) => models::resolve(Some(m)).id,
            None => models::recommended(cfg.speech_gpu).id,
        };
        // A new install starts on the recommended cleanup, Claude Haiku 5.5:
        // nothing is sent until you paste your key and go on.
        let haiku = cfg.cleanup_haiku || !cfg.config_dir.join("env").exists();
        let has_key = cfg.anthropic_key.is_some();
        let anthropic_key = cx.new(|cx| key_input(has_key, window, cx));
        cx.subscribe(&anthropic_key, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.error = None;
                cx.notify();
            }
        })
        .detach();
        let local_model = cfg.model.clone();
        let try_field = cx.new(|cx| TextareaState::new(window, cx).placeholder("Your words land here."));
        cx.subscribe(&try_field, |this, field, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) && !field.read(cx).value().trim().is_empty() {
                this.heard = true;
                cx.notify();
            }
        })
        .detach();
        cx.observe_global::<Jobs>(|_, cx| cx.notify()).detach();
        // macOS's Accessibility switch is flipped in System Settings: look again every second.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let allowed = localflow_desktop::accessibility_allowed();
                let alive = this.update(cx, |this, cx| {
                    if this.accessibility != allowed {
                        this.accessibility = allowed;
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();

        Onboarding {
            platform: Platform::current(),
            index: 0,
            direction: 1.,
            speech,
            haiku,
            anthropic_key,
            has_key,
            local_model,
            mic: Mic::Unasked,
            accessibility: localflow_desktop::accessibility_allowed(),
            try_field,
            focus_try: false,
            holding: false,
            heard: false,
            copied: false,
            error: None,
            cfg,
        }
    }

    fn step(&self) -> Step {
        self.platform.steps()[self.index]
    }

    /// The speech model chosen: a pick, or the one set up already when it
    /// isn't a pick (tiny.en, from the settings) but is downloaded, so going
    /// through again doesn't swap it; else the recommended pick.
    fn speech_id(&self) -> &'static str {
        let listed = PICKS.iter().any(|p| p.id == self.speech);
        if listed || models::installed(self.speech) { self.speech } else { PICKS[self.recommended()].id }
    }

    fn speech_name(&self) -> &'static str {
        let id = self.speech_id();
        PICKS.iter().find(|p| p.id == id).map(|p| p.name).or_else(|| models::find(id).map(|m| m.name)).unwrap_or(id)
    }

    /// Which of the picks suits this computer.
    fn recommended(&self) -> usize {
        let id = models::recommended(self.cfg.speech_gpu).id;
        PICKS.iter().position(|p| p.id == id).unwrap_or(1)
    }

    fn speech_job(&self, cx: &App) -> Option<Job> {
        Jobs::get(&speech_key(self.speech_id()), cx)
    }

    fn speech_ready(&self) -> bool {
        models::installed(self.speech_id())
    }

    fn local_ready(&self) -> bool {
        Config { model: self.local_model.clone(), ..self.cfg.clone() }.local_model_installed()
    }

    fn cleanup_job(&self, cx: &App) -> Option<Job> {
        Jobs::get(MODEL_KEY, cx)
    }

    /// Download the cleanup model: on a thread of its own, going on after the
    /// window closes.
    fn get_model(&mut self, cx: &mut Context<Self>) {
        let cfg = Config { model: self.local_model.clone(), ..self.cfg.clone() };
        Jobs::start(MODEL_KEY, cx, move |progress| crate::cleanup_model::get_ready(&cfg, progress, &AtomicBool::new(false)));
        cx.notify();
    }

    /// What's typed in the API key's field.
    fn typed(&self, cx: &App) -> String {
        self.anthropic_key.read(cx).value().trim().to_string()
    }

    /// There's a key to clean up with: one saved, or one typed.
    fn key_ready(&self, cx: &App) -> bool {
        self.has_key || !self.typed(cx).is_empty()
    }

    /// Clean up a few words with Claude Haiku and the key as typed (else the
    /// saved one), so a key that doesn't work shows here, not in a dictation.
    fn test_key(&mut self, cx: &mut Context<Self>) {
        let typed = self.typed(cx);
        let mut cfg = Config { cleanup_haiku: true, model: self.local_model.clone(), ..self.cfg.clone() };
        if !typed.is_empty() {
            cfg.anthropic_key = Some(Secret(typed.clone()));
        }
        let lf = Localflow::new(cfg);
        Jobs::start(tested_key(&typed), cx, move |_| check_cleanup(&lf).map(|_| ()));
        cx.notify();
    }

    /// The settings as chosen, as env-file changes.
    fn changes(&self) -> Vec<(&'static str, Option<String>)> {
        vec![
            ("LOCALFLOW_CLEANUP", self.haiku.then(|| diagram::HAIKU.into())),
            ("LOCALFLOW_MODEL", (self.local_model != MODEL.id).then(|| self.local_model.clone())),
            ("LOCALFLOW_SPEECH_MODEL", Some(self.speech_id().to_string())),
            // From before localflow ran only its own model.
            ("LOCALFLOW_API_URL", None),
            ("LOCALFLOW_API_KEY", None),
        ]
    }

    /// Save what's chosen so far (and the key you typed, when Claude Haiku
    /// cleans up), and mark the onboarding as not finished.
    fn save(&mut self, cx: &App) -> Result<(), String> {
        let dir = self.cfg.config_dir.clone();
        let key = Some(self.typed(cx)).filter(|k| self.haiku && !k.is_empty());
        write_settings(&dir, &self.changes(), key.as_deref())?;
        self.has_key |= key.is_some();
        std::fs::write(dir.join(MARKER), "").map_err(|e| e.to_string())?;
        after_save()
    }

    fn ask_mic(&mut self, cx: &mut Context<Self>) {
        self.mic = Mic::Asking;
        // Opening the microphone is what makes macOS ask.
        let task = cx.background_executor().spawn(async move {
            localflow_speech::Recorder::start(|_| {}).map(|recorder| {
                std::thread::sleep(Duration::from_millis(400));
                recorder.stop();
            })
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.mic = match result {
                    Ok(()) => Mic::Allowed,
                    Err(e) => Mic::Failed(e.to_string()),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn go(&mut self, to: usize, cx: &mut Context<Self>) {
        let to = to.min(self.platform.steps().len() - 1);
        self.direction = if to >= self.index { 1. } else { -1. };
        self.index = to;
        self.error = None;
        self.focus_try = self.step() == Step::Try;
        cx.notify();
    }

    fn next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.step() {
            Step::Speech => {
                let id = self.speech_id();
                if !models::installed(id) {
                    Jobs::start(speech_key(id), cx, move |progress| {
                        models::download(id, progress, &AtomicBool::new(false)).map(|_| ()).map_err(|e| e.to_string())
                    });
                }
            }
            Step::Cleanup => {
                if self.haiku && !self.key_ready(cx) {
                    self.error = Some(format!("Paste your Anthropic API key, or pick {}.", MODEL.id));
                    cx.notify();
                    return;
                }
                if let Err(e) = self.save(cx) {
                    self.error = Some(format!("Couldn't save the settings: {e}"));
                    cx.notify();
                    return;
                }
                if !self.local_ready() && !matches!(self.cleanup_job(cx), Some(Job::Running(..) | Job::Done)) {
                    self.get_model(cx);
                }
            }
            Step::Done => return self.finish(window, cx),
            _ => {}
        }
        self.go(self.index + 1, cx);
    }

    /// Save once more (you may have gone back and changed something), and close.
    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.save(cx) {
            Ok(()) => {
                let _ = std::fs::remove_file(self.cfg.config_dir.join(MARKER));
                window.remove_window();
            }
            Err(e) => {
                self.error = Some(format!("Couldn't save the settings: {e}"));
                cx.notify();
            }
        }
    }

    /// Hold-to-talk on the keycaps: the same as holding the hotkey.
    fn press(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.holding || !self.speech_ready() {
            return;
        }
        self.try_field.update(cx, |field, cx| field.focus(window, cx));
        self.holding = true;
        run(&["start"]);
        cx.notify();
    }

    fn release(&mut self, cx: &mut Context<Self>) {
        if !self.holding {
            return;
        }
        self.holding = false;
        run(&["stop"]);
        cx.notify();
    }
}

/// Run localflow with `args`, without waiting.
fn run(args: &[&str]) {
    if let Err(e) = Command::new(me()).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
        eprintln!("onboarding: couldn't run localflow {}: {e}", args.join(" "));
    }
}

/// Linux: the Hyprland key bindings, short enough to read in a window.
/// `all` adds raw dictation (F10) and learning from a fix (F8).
pub(super) fn bindings(all: bool) -> String {
    let exe = crate::setup::app_exe().display().to_string();
    let exe = if exe.contains(' ') { format!("'{exe}'") } else { exe };
    let mut lines = vec![
        format!("local lf = \"{exe}\""),
        "hl.unbind(\"SUPER + CTRL + X\")".to_string(),
        "hl.unbind(\"F9\")".to_string(),
        "o.bind(\"SUPER + CTRL + X\", \"Toggle dictation\", lf .. \" toggle\")".to_string(),
        "o.bind(\"F9\", \"Start dictation\", lf .. \" start\")".to_string(),
        "o.bind(\"F9\", \"Stop dictation\", lf .. \" stop\", { release = true })".to_string(),
    ];
    if all {
        lines.extend([
            "o.bind(\"F10\", \"Start raw dictation\", lf .. \" start raw\")".to_string(),
            "o.bind(\"F10\", \"Stop raw dictation\", lf .. \" stop\", { release = true })".to_string(),
            "o.bind(\"F8\", \"Learn from a fix\", lf .. \" learn\")".to_string(),
        ]);
    }
    lines.join("\n")
}

/* ------------------------------------------------------------- pieces */

fn icon(name: &str, size: f32, color: Hsla) -> Svg {
    svg().path(SharedString::from(format!("icons/{name}.svg"))).size(px(size)).flex_none().text_color(color)
}

/// The heading a step opens with, as far from the line above as from what follows.
fn head(title: &str, body: impl IntoElement, p: &Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(10.))
        .px(px(40.))
        .pt(px(36.))
        .pb(px(28.))
        .child(div().text_size(px(28.)).line_height(px(34.)).font_weight(FontWeight::SEMIBOLD).text_color(p.fg).child(title.to_string()))
        .child(div().max_w(px(448.)).text_center().text_size(px(15.)).line_height(px(24.)).text_color(p.dim).child(body))
}

fn note(icon_name: &str, text: impl Into<SharedString>, p: &Palette) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .text_size(px(12.))
        .text_color(p.dim)
        .child(icon(icon_name, 12., p.dim))
        .child(text.into())
}

fn progress_bar(fraction: f32, p: &Palette) -> Div {
    div()
        .relative()
        .w(px(64.))
        .h(px(3.))
        .rounded_full()
        .overflow_hidden()
        .bg(p.muted)
        .child(div().absolute().top_0().left_0().h_full().rounded_full().bg(p.primary).w(relative(fraction.clamp(0., 1.))))
}

fn mono(text: impl Into<SharedString>, p: &Palette) -> Div {
    div().font_family(look::MONO).text_size(px(12.)).text_color(p.dim).child(text.into())
}

/* -------------------------------------------------------------- steps */

impl Onboarding {
    /// A cell you pick, one of a group: the blue line runs along its top.
    fn option(
        &self,
        id: (&'static str, usize),
        checked: bool,
        children: Vec<AnyElement>,
        on_pick: impl Fn(&mut Onboarding, &mut Context<Onboarding>) + 'static,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hover = p.hover;
        div()
            .id(id)
            .relative()
            .flex()
            .flex_col()
            .w_full()
            .gap(px(8.))
            .px(px(24.))
            .py(px(20.))
            .cursor_pointer()
            .when(checked, |d| d.bg(p.tint))
            .when(!checked, |d| d.hover(move |s| s.bg(hover)))
            .child(look::chosen_line((id.0, id.1 + 100), checked, p))
            .children(children)
            .on_click(cx.listener(move |this, _, _, cx| {
                on_pick(this, cx);
                cx.notify();
            }))
            .into_any_element()
    }

    fn welcome(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let palette = *p;
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(34.))
            .pb(px(24.))
            .child(dot_grid(p.rail))
            .child(div().size(px(96.)).with_animation(
                "logo",
                Animation::new(Duration::from_millis(1100)),
                move |el, t| el.child(look::logo(96., t, &palette)),
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div().text_size(px(40.)).line_height(px(44.)).font_weight(FontWeight::SEMIBOLD).text_color(p.fg).child("Welcome to Localflow"),
                    )
                    .child(
                        div()
                            .max_w(px(384.))
                            .text_center()
                            .text_size(px(15.))
                            .line_height(px(24.))
                            .text_color(p.dim)
                            .child("Talk, and get clean text where you type. A few quick steps and you're set."),
                    )
                    .relative()
                    .with_animation("welcome-text", Animation::new(Duration::from_millis(900)).with_easing(ease_out_quint()), |el, t| {
                        let t = ((t - 0.45) / 0.55).clamp(0., 1.);
                        el.opacity(t).top(px((1. - t) * 8.))
                    })

            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(20.))
                    .child(primary_button("start", "Get started", true, p).on_click(cx.listener(|this, _, window, cx| this.next(window, cx))))
                    .child(note("lock", "Runs on your computer. Nothing leaves it unless you choose Claude Haiku.", p))
                    .relative()
                    .with_animation("welcome-actions", Animation::new(Duration::from_millis(1000)).with_easing(ease_out_quint()), |el, t| {
                        let t = ((t - 0.55) / 0.45).clamp(0., 1.);
                        el.opacity(t).top(px((1. - t) * 8.))
                    })

            )
    }

    fn speech(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let chosen = self.speech_id();
        let recommended = self.recommended();
        let cells = PICKS
            .iter()
            .enumerate()
            .map(|(i, pick)| {
                let checked = pick.id == chosen;
                let size = models::find(pick.id).map_or(0, |m| m.size_mb());
                let id = pick.id;
                self.option(
                    ("model", i),
                    checked,
                    vec![
                        div()
                            .flex()
                            .items_baseline()
                            .justify_between()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if checked { p.fg } else { p.fg.opacity(0.7) })
                                    .child(pick.name),
                            )
                            .when(i == recommended, |d| {
                                d.child(div().text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(p.primary).child("Recommended"))
                            })
                            .into_any_element(),
                        div().text_size(px(13.)).line_height(px(18.)).text_color(p.dim).child(pick.body).into_any_element(),
                        div()
                            .mt_auto()
                            .pt(px(4.))
                            .child(mono(if models::installed(id) { "Downloaded".to_string() } else { format!("{size} MB") }, p))
                            .into_any_element(),
                    ],
                    move |this, _| this.speech = id,
                    p,
                    cx,
                )
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .child(head("How it hears you", "A speech model turns your English into words, right here on this computer. Pick one; it downloads while you finish setting up.", p))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(20.))
                    .child(band(cells, p))
                    // Yours isn't one of these: it stays unless you pick one.
                    .when(!PICKS.iter().any(|p| p.id == chosen), |d| {
                        d.child(note("check", format!("Keeping {}, the model you use now. Pick one to change it.", self.speech_name()), p))
                    })
                    .child(note("cpu", if GPU_BUILD { "Runs on your GPU when there is one, and loads only while it transcribes." } else { "Runs on the CPU for now, and loads only while it transcribes." }, p)),
            )
    }

    fn cleanup(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let local_size = if self.local_ready() { "Downloaded".to_string() } else { format!("{} MB", MODEL.size_mb()) };
        let choices = [
            (
                true,
                "Claude Haiku 5.5",
                "More accurate than the local model, with your Anthropic API key. What you say is sent to Anthropic to be cleaned up.",
                (if self.has_key { "Key saved" } else { "Needs a key" }).to_string(),
            ),
            (false, MODEL.id, "localflow's own model. It runs on your computer; nothing leaves it.", local_size),
        ];
        let cells = choices
            .into_iter()
            .enumerate()
            .map(|(i, (haiku, name, body, detail))| {
                let checked = self.haiku == haiku;
                self.option(
                    ("cleanup", i),
                    checked,
                    vec![
                        div()
                            .flex()
                            .items_baseline()
                            .justify_between()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if checked { p.fg } else { p.fg.opacity(0.7) })
                                    .child(name),
                            )
                            .when(haiku, |d| {
                                d.child(div().text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(p.primary).child("Recommended"))
                            })
                            .into_any_element(),
                        div().text_size(px(13.)).line_height(px(18.)).text_color(p.dim).child(body).into_any_element(),
                        div().mt_auto().pt(px(4.)).child(mono(detail, p)).into_any_element(),
                    ],
                    move |this, _| {
                        this.haiku = haiku;
                        this.error = None;
                    },
                    p,
                    cx,
                )
            })
            .collect();
        let detail = if self.haiku {
            self.haiku_detail(p, cx)
        } else {
            div().flex().flex_col().items_center().gap(px(14.)).px(px(32.)).pt(px(22.)).child(self.local_detail(p, cx))
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(head(
                "How it cleans up",
                "A language model turns what you said into what you meant: no fillers, no changes of mind, proper punctuation.",
                p,
            ))
            .child(band(cells, p))
            .child(detail)
    }

    /// Claude Haiku's side of the cleanup step: your API key, and a test of it.
    fn haiku_detail(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        // The test of the key the field holds now, if it had one.
        let job = Jobs::get(&tested_key(&self.typed(cx)), cx);
        let busy = matches!(job, Some(Job::Running(..)));
        let ready = self.key_ready(cx) && !busy;
        let result = match job {
            Some(Job::Done) => Some(div().flex().items_center().gap(px(6.)).text_color(p.primary).child(icon("check", 14., p.primary)).child("The key works")),
            Some(Job::Failed(e)) => Some(div().text_color(p.record).child(format!("Didn't work: {e}"))),
            _ => None,
        };
        let test = secondary_button("test-key", if busy { "Testing…" } else { "Test" }, ready, p).on_click(cx.listener(move |this, _, _, cx| {
            if ready {
                this.test_key(cx);
            }
        }));
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .px(px(24.))
            .pt(px(18.))
            .child(key_row(&self.anthropic_key, p).child(test))
            .children(result.map(|r| r.text_size(px(13.)).line_height(px(18.))))
            .child(key_note(
                "From console.anthropic.com, kept on this computer, readable only by you. localflow's own model downloads \
                 too, and cleans up here when Claude can't be reached.",
                p,
            ))
    }

    fn local_detail(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let note = |text: String| div().max_w(px(520.)).text_center().text_size(px(13.)).line_height(px(18.)).text_color(p.dim).child(text);
        let action = if self.local_ready() {
            div().flex().items_center().gap(px(6.)).text_size(px(13.)).text_color(p.primary).child(icon("check", 14., p.primary)).child("Downloaded")
        } else if self.local_model != MODEL.id {
            div().text_size(px(13.)).text_color(p.record).child(format!("{} doesn't exist", self.local_model))
        } else {
            match Jobs::get(MODEL_KEY, cx) {
                Some(job @ Job::Running(..)) => job_progress(&job, p),
                Some(Job::Failed(e)) => div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .child(div().max_w(px(420.)).text_center().text_size(px(12.)).text_color(p.record).child(format!("Couldn't download it: {e}")))
                    .child(secondary_button("retry-model", "Try again", true, p).on_click(cx.listener(|this, _, _, cx| this.get_model(cx)))),
                _ => note(format!("Continue downloads {} while you go on.", crate::cleanup_model::described())),
            }
        };
        div().flex().flex_col().items_center().gap(px(14.)).child(action).child(
            div()
                .max_w(px(400.))
                .text_center()
                .text_size(px(12.))
                .line_height(px(18.))
                .text_color(p.dim)
                .child(if GPU_BUILD { "It runs inside localflow, on your GPU when there is one, and loads only while you dictate." } else { "It runs inside localflow, on the CPU for now, and loads only while you dictate." }),
        )
    }

    fn permissions(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let items = [
            ("mic", "mic", "Microphone", "To hear you, only while you hold the keys.", self.mic == Mic::Allowed),
            ("access", "person-standing", "Accessibility", "For the hotkey, and to paste where you were typing.", self.accessibility),
        ];
        let cells = items
            .into_iter()
            .map(|(id, icon_name, title, body, on)| {
                let action = if on {
                    div().h(px(32.)).flex().items_center().gap(px(6.)).text_size(px(14.)).font_weight(FontWeight::MEDIUM).text_color(p.primary).child(icon("check", 15., p.primary)).child("Allowed")
                } else if id == "mic" {
                    let asking = self.mic == Mic::Asking;
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(div().flex().child(secondary_button("allow-mic", if asking { "Waiting for macOS…" } else { "Allow" }, !asking, p).when(!asking, |b| {
                            b.on_click(cx.listener(|this, _, _, cx| this.ask_mic(cx)))
                        })))
                        .when_some(if let Mic::Failed(e) = &self.mic { Some(e.clone()) } else { None }, |d, e| {
                            d.child(div().text_size(px(12.)).text_color(p.record).child(e))
                        })
                } else {
                    div().flex().child(secondary_button("allow-access", "Allow", true, p).on_click(|_, _, _| {
                        // macOS prompts once; after a Deny (or an update, which makes
                        // it a new app to macOS) only the pane itself can switch it on.
                        localflow_desktop::ask_accessibility();
                        localflow_desktop::open_accessibility_settings();
                    }))
                };
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .w_full()
                    .gap(px(18.))
                    .px(px(24.))
                    .py(px(24.))
                    .child(look::chosen_line(("perm", id.len()), on, p))
                    .child(
                        div()
                            .size(px(36.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(if on { p.tint_strong } else { p.muted })
                            .child(icon(icon_name, 16., if on { p.primary } else { p.fg.opacity(0.7) })),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(p.fg).child(title))
                            .child(div().h(px(36.)).text_size(px(13.)).line_height(px(18.)).text_color(p.dim).child(body)),
                    )
                    .child(action)
                    .into_any_element()
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .child(head("Two permissions", "macOS asks for these once. Localflow uses them only while you dictate, and never records in the background.", p))
            .child(band(cells, p))
    }


    fn keys(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let text = bindings(false);
        let copy = text.clone();
        div()
            .flex()
            .flex_col()
            .child(head(
                "Bind your keys",
                "Your compositor owns the keys, so nothing runs between dictations. On Hyprland, add these to ~/.config/hypr/bindings.lua.",
                p,
            ))
            .child(
                div().px(px(32.)).child(
                    div()
                        .relative()
                        .rounded(px(10.))
                        .bg(p.muted)
                        .pl(px(16.))
                        .pr(px(88.))
                        .py(px(14.))
                        .font_family(look::MONO)
                        .text_size(px(11.5))
                        .line_height(px(20.))
                        .text_color(p.fg.opacity(0.8))
                        .children(text.lines().map(|l| div().whitespace_nowrap().child(l.to_string())))
                        .child(
                            div().absolute().top(px(10.)).right(px(10.)).child(
                                secondary_button("copy", if self.copied { "Copied" } else { "Copy" }, true, p).on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                                        this.copied = true;
                                        cx.notify();
                                    },
                                )),
                            ),
                        ),
                ),
            )
            .child(
                div()
                    .pt(px(18.))
                    .px(px(40.))
                    .text_center()
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .text_color(p.dim)
                    .child("On other desktops, bind a key to “localflow toggle”, or “localflow start” on press and “localflow stop” on release."),
            )
    }

    fn try_it(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let ready = self.speech_ready();
        let held = self.holding;
        let body = match self.platform {
            Platform::Linux => "Hold F9, say something, and let go. Or hold the key below.",
            _ => "Hold the keys, say something, and let go. Or tap them, talk, and tap again.",
        };
        let keycaps = div()
            .id("keycaps")
            .flex()
            .gap(px(6.))
            .when(ready, |d| d.cursor_pointer())
            .when(!ready, |d| d.opacity(0.5))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.press(window, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.release(cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.release(cx)))
            .children(self.platform.keys().iter().map(|(glyph, label, wide)| look::keycap(glyph, label, *wide, held, p)));
        let hint = if ready {
            None
        } else {
            let job = self.speech_job(cx);
            Some(match job {
                Some(Job::Failed(e)) => div().text_color(p.record).child(format!("The speech model didn't download: {e}")),
                Some(job) => div().text_color(p.dim).child(format!("The speech model is still downloading · {}%", (job.fraction() * 100.) as u32)),
                None => div().text_color(p.dim).child("Go back and pick a speech model first."),
            })
        };
        div()
            .flex()
            .flex_col()
            .child(head("Try it", body, p))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(24.))
                    .child(keycaps)
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .child(dashes(false, p.rail))
                            .child(
                                div()
                                    .relative()
                                    .h(px(148.))
                                    .px(px(32.))
                                    .py(px(20.))
                                    .child(dot_grid(p.rail))
                                    .child(Textarea::new(&self.try_field).appearance(false).h_full().text_size(px(20.)).text_color(p.fg)),
                            )
                            .child(dashes(false, p.rail)),
                    )
                    .child(
                        div()
                            .h(px(18.))
                            .text_size(px(13.))
                            .children(hint)
                            .when(ready && self.heard, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .text_color(p.primary)
                                        .child(icon("check", 14., p.primary))
                                        .child("That's it. It works anywhere you type."),
                                )
                            }),
                    ),
            )
    }

    fn done(&self, p: &Palette, cx: &App) -> Div {
        let speech_note = match self.speech_job(cx) {
            Some(job @ Job::Running(..)) => format!("Downloading · {}%", (job.fraction() * 100.) as u32),
            Some(Job::Failed(_)) => "Didn't download".to_string(),
            _ if self.speech_ready() => "Ready".to_string(),
            _ => "Not downloaded".to_string(),
        };
        let cleanup_note = match self.cleanup_job(cx) {
            Some(job @ Job::Running(..)) => format!("Downloading · {}%", (job.fraction() * 100.) as u32),
            Some(Job::Failed(_)) => "Didn't download".to_string(),
            _ if self.local_ready() => "Ready".to_string(),
            _ => "Not downloaded".to_string(),
        };
        let keys = match self.platform {
            Platform::Mac => ("Option Shift Space", "Hold or tap"),
            Platform::Windows => ("Ctrl Shift Space", "Hold or tap"),
            Platform::Linux => ("F9", "Super Ctrl X toggles"),
        };
        let cleanup = if self.haiku { ("Claude Haiku 5.5".to_string(), "With your API key".to_string()) } else { (MODEL.id.to_string(), cleanup_note) };
        let cells = [
            ("Speech", self.speech_name().to_string(), speech_note),
            ("Cleanup", cleanup.0, cleanup.1),
            ("Keys", keys.0.to_string(), keys.1.to_string()),
        ]
        .into_iter()
        .map(|(label, value, note)| {
            div()
                .flex()
                .flex_col()
                .w_full()
                .gap(px(6.))
                .px(px(24.))
                .py(px(20.))
                .child(div().text_size(px(12.)).text_color(p.dim).child(label))
                .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(p.fg).whitespace_nowrap().child(value))
                .child(div().text_size(px(13.)).text_color(p.dim).whitespace_nowrap().child(note))
                .into_any_element()
        })
        .collect();
        let body = match self.platform {
            Platform::Linux => "Nothing runs until you press your keys. Open Localflow from your launcher to change any of this.",
            Platform::Mac => "Localflow starts when you sign in and stays out of the way. Open it again to change any of this.",
            Platform::Windows => "Localflow starts when you sign in and stays out of the way. Open it from the Start menu to change any of this.",
        };
        let (primary, primary_fg) = (p.primary, p.primary_fg);
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(18.))
                    .px(px(40.))
                    .pt(px(36.))
                    .pb(px(28.))
                    .child(div().size(px(48.)).flex().items_center().justify_center().with_spring(
                        "done-check",
                        SpringAnimation::new(SPRING).to(1.).from(0.4),
                        move |el, v| {
                            let s = 48. * v.max(0.);
                            el.child(
                                div()
                                    .size(px(s))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_full()
                                    .bg(primary)
                                    .opacity(v.clamp(0., 1.))
                                    .child(icon("check", 20. * v.clamp(0., 1.2), primary_fg)),
                            )
                        },
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(10.))
                            .child(div().text_size(px(28.)).line_height(px(34.)).font_weight(FontWeight::SEMIBOLD).text_color(p.fg).child("You're set"))
                            .child(div().max_w(px(448.)).text_center().text_size(px(15.)).line_height(px(24.)).text_color(p.dim).child(body)),
                    ),
            )
            .child(band(cells, p))
            .child(
                div()
                    .px(px(40.))
                    .pt(px(22.))
                    .text_center()
                    .text_size(px(13.))
                    .line_height(px(20.))
                    .text_color(p.dim)
                    .child("Talk the way you think. Say “wait, actually…” to change your mind, “new paragraph” to break it up, and “…and send it” in a coding agent."),
            )
    }

    fn header(&self, p: &Palette) -> Div {
        let steps = self.platform.steps();
        let step = self.step();
        div()
            .relative()
            .flex_none()
            .h(px(48.))
            .flex()
            .items_center()
            .justify_center()
            .when(step != Step::Welcome, |d| {
                d.child(div().flex().items_center().gap(px(20.)).children(steps.iter().enumerate().filter(|(_, s)| !matches!(s, Step::Welcome | Step::Done)).map(
                    |(i, s)| {
                        let (dot, text) = if i <= self.index { (p.primary, if i == self.index { p.fg } else { p.fg.opacity(0.55) }) } else { (p.rail, p.faint) };
                        div().flex().items_center().gap(px(6.)).text_size(px(12.)).text_color(text).child(div().size(px(6.)).rounded_full().bg(dot)).child(s.label())
                    },
                )))
            })
    }

    fn footer(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let step = self.step();
        let status: Option<Div> = if let Some(e) = &self.error {
            Some(div().text_color(p.record).child(e.clone()))
        } else if step == Step::Done {
            None
        } else {
            // The cleanup step shows the download itself, unless Claude Haiku is picked there.
            let cleanup = if step == Step::Cleanup && !self.haiku { None } else { self.cleanup_job(cx) };
            match self.speech_job(cx) {
                Some(Job::Done) | None if matches!(cleanup, Some(Job::Running(..))) => cleanup.map(|job| job_progress(&job, p)),
                None if matches!(cleanup, Some(Job::Failed(_))) => Some(div().text_color(p.record).child("The cleanup model didn't download: go back to Cleanup to try again")),
                Some(job @ Job::Running(..)) => Some(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(progress_bar(job.fraction(), p))
                        .child(format!("Downloading {}", self.speech_name()))
                        .child(mono(format!("{}%", (job.fraction() * 100.) as u32), p)),
                ),
                Some(Job::Failed(e)) => Some(div().text_color(p.record).child(format!("The speech model didn't download: {e}"))),
                Some(Job::Done) => Some(div().flex().items_center().gap(px(8.)).child(icon("check", 14., p.primary)).child("Speech model ready")),
                None => None,
            }
        };
        let label = match step {
            Step::Done => "Start dictating",
            Step::Permissions if !(self.accessibility && self.mic == Mic::Allowed) => "Skip for now",
            _ => "Continue",
        };
        div()
            .flex_none()
            .flex()
            .flex_col()
            .child(dashes(false, p.rail))
            .child(
                div()
                    .h(px(64.))
                    .px(px(24.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_size(px(12.)).text_color(p.dim).children(status))
                    .child(ghost_button("back", "Back", p).on_click(cx.listener(|this, _, _, cx| {
                        if this.index > 0 {
                            this.go(this.index - 1, cx)
                        }
                    })))
                    .child(primary_button("next", label, true, p).on_click(cx.listener(|this, _, window, cx| this.next(window, cx)))),
            )
    }
}

impl Render for Onboarding {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(window);
        if self.focus_try {
            self.focus_try = false;
            self.try_field.update(cx, |field, cx| field.focus(window, cx));
        }
        let step = self.step();
        let middle: Vec<Step> = self.platform.steps().iter().copied().filter(|s| !matches!(s, Step::Welcome | Step::Done)).collect();
        let progress = match step {
            Step::Welcome => 0.,
            Step::Done => 1.,
            s => (middle.iter().position(|m| *m == s).unwrap_or(0) as f32 + 0.5) / middle.len() as f32,
        };
        let content = match step {
            Step::Welcome => self.welcome(&p, cx),
            Step::Speech => self.speech(&p, cx),
            Step::Cleanup => self.cleanup(&p, cx),
            Step::Permissions => self.permissions(&p, cx),
            Step::Keys => self.keys(&p, cx),
            Step::Try => self.try_it(&p, cx),
            Step::Done => self.done(&p, cx),
        };
        let direction = self.direction;
        let rail = p.rail;
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.bg)
            .text_color(p.fg)
            .font_family(look::SANS)
            .text_size(px(14.))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "enter" && !event.is_held && this.step() != Step::Try {
                    this.next(window, cx);
                }
            }))
            .child(self.header(&p))
            .child(
                div().relative().flex_none().child(dashes(false, rail)).child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .h(px(1.))
                        .bg(p.primary)
                        .with_spring("progress", spring(SOFT, progress), |el, v| el.w(relative(v.clamp(0., 1.)))),
                ),
            )
            .child(
                div().flex_1().min_h_0().flex().justify_center().overflow_hidden().child(
                    div()
                        .relative()
                        .w(px(COLUMN))
                        .h_full()
                        .flex()
                        .flex_col()
                        .child(div().absolute().top_0().bottom_0().left_0().child(dashes(true, rail)))
                        .child(div().absolute().top_0().bottom_0().right_0().child(dashes(true, rail)))
                        .child(
                            div()
                                .relative()
                                .size_full()
                                .flex()
                                .flex_col()
                                .child(content)
                                .with_animation(
                                    SharedString::from(format!("step-{}", self.index)),
                                    Animation::new(Duration::from_millis(450)).with_easing(ease_out_quint()),
                                    move |el, t| el.opacity(t.clamp(0., 1.)).left(px((1. - t) * 28. * direction)),
                                ),
                        ),
                ),
            )
            .when(step != Step::Welcome, |d| d.child(self.footer(&p, cx)))
    }
}
