//! The settings window: the speech model (downloaded here) and microphone,
//! the cleanup (localflow-clean on this computer, or Claude Haiku 5.5 with your API key), the diagram model
//! ("visualize …"), dictation, and the keys to dictate with. Saves to the env file the rest of localflow reads
//! (`localflow_core::Config`).

use std::path::Path;
use std::sync::atomic::AtomicBool;

use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::select::{SearchableVec, Select, SelectState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::theme::Theme;
use gpui_kit::component::{IndexPath, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use localflow_core::diagram::{self, Request};
use localflow_core::local::MODEL;
use localflow_core::{Config, Localflow, Secret, save_anthropic_key, save_settings};
use localflow_speech::{Microphone, microphones, models};

use super::jobs::{self, Jobs, MODEL_KEY, diagram_key, speech_key};
use super::look::{self, Palette};

const SUBMIT: &[(&str, &str)] = &[("When you say \"send it\"", "said"), ("Always", "always"), ("Never", "never")];

type Choice = Entity<SelectState<SearchableVec<SharedString>>>;

#[derive(Clone, Debug, PartialEq)]
enum Job {
    Idle,
    Running(Option<(u64, u64)>),
    Done(String),
    Failed(String),
}

struct State {
    quit_with_settings: bool,
    /// The first-run window instead of the settings, even when set up.
    onboarding: bool,
    window: Option<AnyWindowHandle>,
}

impl Global for State {}

pub fn init(quit_with_settings: bool, onboarding: bool, cx: &mut App) {
    cx.set_global(State { quit_with_settings, onboarding, window: None });
    cx.on_window_closed(|cx, id| {
        let state = cx.global_mut::<State>();
        if state.window.is_some_and(|w| w.window_id() == id) {
            state.window = None;
            if state.quit_with_settings {
                // A download started in the window finishes first.
                super::jobs::Jobs::quit_when_idle(cx);
            }
        }
    })
    .detach();
}

/// Open the settings window, or bring it to the front. The first time (or
/// until the onboarding is finished), the onboarding opens instead.
pub fn open(cx: &mut App) {
    if let Some(window) = cx.global::<State>().window
        && window.update(cx, |_, window, _| window.activate_window()).is_ok()
    {
        return;
    }
    if cx.global::<State>().onboarding || super::onboarding::needed() {
        match super::onboarding::open(cx) {
            Ok(window) => {
                cx.global_mut::<State>().window = Some(window);
                cx.activate(true);
            }
            Err(e) => eprintln!("onboarding: {e:#}"),
        }
        return;
    }
    let size = size(px(WINDOW.0), px(WINDOW.1));
    let options = WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some("Localflow".into()),
            // macOS: the traffic lights sit in the window's own top row, by the tabs.
            appears_transparent: cfg!(target_os = "macos"),
            traffic_light_position: Some(point(px(16.), px(16.))),
        }),
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size, cx))),
        window_min_size: Some(size),
        is_resizable: false,
        app_id: Some("localflow".into()),
        focus: true,
        ..Default::default()
    };
    match gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| SettingsView::new(window, cx))) {
        Ok((window, _)) => {
            cx.global_mut::<State>().window = Some(window);
            cx.activate(true);
        }
        Err(e) => eprintln!("settings: {e:#}"),
    }
}

pub struct SettingsView {
    cfg: Config,
    speech_model: &'static str,
    gpu: bool,
    /// The GPU switch as last saved (or read): one switch stands for both GPU
    /// settings, so they're written only when it's moved, and a
    /// LOCALFLOW_CLEANUP_GPU=off set by hand stays otherwise.
    gpu_saved: bool,
    mic: Choice,
    /// The microphone select's rows, as (label, LOCALFLOW_MIC).
    mics: Vec<(SharedString, Option<String>)>,
    /// Clean up with Claude Haiku 5.5 instead of on this computer.
    cleanup_haiku: bool,
    /// localflow-clean, or the .gguf file the env file names.
    local_model: String,
    check: Job,
    /// What draws diagrams: an id from diagram::MODELS, a .gguf file, or "off".
    diagram_model: String,
    /// Drawing a test diagram.
    drawn: Job,
    /// Your Anthropic API key, for cleaning up and drawing with Claude Haiku:
    /// typed here, saved to a file of its own.
    anthropic_key: Entity<InputState>,
    /// A key is saved (or set in the environment).
    has_key: bool,
    submit: &'static str,
    history: bool,
    saved: Job,
    tab: Section,
    copied: bool,
}

/// The window's tabs, in the header.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Section {
    Speech,
    Cleanup,
    Visualize,
    Dictation,
    Keys,
}

const WINDOW: (f32, f32) = (760., 620.);
/// The column between the dashed rails.
const COLUMN: f32 = 600.;

/// The value for `value` among `items`, or the first.
fn pick(items: &[(&'static str, &'static str)], value: &str) -> &'static str {
    items.iter().find(|(_, v)| *v == value).map_or(items[0].1, |(_, v)| *v)
}

/// The microphone select's rows, as (label, LOCALFLOW_MIC): the system's
/// default, then the microphones there are, then the saved one when it isn't
/// there now, so saving with the headset unplugged doesn't forget it.
fn mic_rows(saved: Option<&str>, mics: Vec<Microphone>) -> Vec<(SharedString, Option<String>)> {
    // Ids compared trimmed, as recording finds the microphone.
    let saved = saved.map(str::trim).filter(|s| !s.is_empty());
    let missing = saved.filter(|s| !mics.iter().any(|m| m.id.trim() == *s)).map(|s| (format!("{s} (not available)").into(), Some(s.to_string())));
    let mut rows = vec![(SharedString::from("System default"), None)];
    rows.extend(mics.into_iter().map(|m| (m.name.into(), Some(m.id.trim().to_string()))));
    rows.extend(missing);
    rows
}

fn env_var(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

impl SettingsView {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> SettingsView {
        let cfg = Config::from_env();
        let submit = cfg.submit.value().unwrap_or("said");
        let local_model = cfg.model.clone();
        let mics = mic_rows(cfg.mic.as_deref(), microphones());
        let mic = mics.iter().position(|(_, m)| *m == cfg.mic).unwrap_or(0);
        let labels: Vec<SharedString> = mics.iter().map(|(label, _)| label.clone()).collect();

        let view = SettingsView {
            speech_model: models::resolve(cfg.speech_model.as_deref()).id,
            gpu: cfg.speech_gpu,
            gpu_saved: cfg.speech_gpu,
            mic: cx.new(|cx| SelectState::new(SearchableVec::new(labels), Some(IndexPath::new(mic)), window, cx)),
            mics,
            cleanup_haiku: cfg.cleanup_haiku,
            local_model,
            check: Job::Idle,
            diagram_model: cfg.diagram_model.clone(),
            drawn: Job::Idle,
            anthropic_key: cx.new(|cx| key_input(cfg.anthropic_key.is_some(), window, cx)),
            has_key: cfg.anthropic_key.is_some(),
            submit: pick(SUBMIT, submit),
            history: cfg.history,
            saved: Job::Idle,
            tab: Section::Speech,
            copied: false,
            cfg,
        };
        // The downloads run in Jobs, to finish after the window closes.
        cx.observe_global::<Jobs>(|_, cx| cx.notify()).detach();
        cx.observe_window_appearance(window, |_, window, cx| {
            Theme::sync_system_appearance(Some(window), cx);
            look::apply_theme(cx);
        })
        .detach();
        view
    }

    /// The microphone chosen in the select: None for the system's default.
    fn mic(&self, cx: &App) -> Option<String> {
        let label = self.mic.read(cx).selected_value().cloned();
        self.mics.iter().find(|(l, _)| Some(l) == label.as_ref()).and_then(|(_, mic)| mic.clone())
    }

    /// The settings as chosen in the window, as env-file changes.
    fn changes(&self, cx: &App) -> Vec<(&'static str, Option<String>)> {
        let mut changes = vec![
            ("LOCALFLOW_CLEANUP", self.cleanup_haiku.then(|| diagram::HAIKU.into())),
            ("LOCALFLOW_MODEL", (self.local_model != MODEL.id).then(|| self.local_model.clone())),
            ("LOCALFLOW_SPEECH_MODEL", Some(self.speech_model.to_string())),
            ("LOCALFLOW_MIC", self.mic(cx)),
            ("LOCALFLOW_SUBMIT", (self.submit != "said").then(|| self.submit.into())),
            ("LOCALFLOW_HISTORY", (!self.history).then(|| "off".into())),
            ("LOCALFLOW_DIAGRAM_MODEL", (self.diagram_model != diagram::MODELS[0].id).then(|| self.diagram_model.clone())),
            // Settings localflow no longer has: drop them from an older env file.
            ("LOCALFLOW_API_URL", None),
            ("LOCALFLOW_API_KEY", None),
            ("LOCALFLOW_REVIEW_MODEL", None),
            ("LOCALFLOW_LANGUAGE", None),
            ("LOCALFLOW_ASIDES", None),
            ("LOCALFLOW_LEARN", None),
        ];
        if self.gpu != self.gpu_saved {
            let gpu = (!self.gpu).then(|| "off".to_string());
            changes.extend([("LOCALFLOW_SPEECH_GPU", gpu.clone()), ("LOCALFLOW_CLEANUP_GPU", gpu)]);
        }
        changes
    }

    /// The cleanup engine as set up in the window (saved or not), for "Test".
    fn engine(&self, cx: &App) -> Localflow {
        let changes = self.changes(cx);
        let dir = self.cfg.config_dir.clone();
        let get = move |k: &str| -> Option<String> {
            match changes.iter().find(|(name, _)| *name == k) {
                Some((_, value)) => Some(value.clone().unwrap_or_default()),
                None => env_var(k),
            }
        };
        let mut cfg = Config::from_vars(&get, dir);
        if let Some(key) = self.typed_key(cx) {
            cfg.anthropic_key = Some(Secret(key));
        }
        Localflow::new(cfg)
    }

    /// The API key typed in the field, if any.
    fn typed_key(&self, cx: &App) -> Option<String> {
        Some(self.anthropic_key.read(cx).value().trim().to_string()).filter(|k| !k.is_empty())
    }

    /// The local model is here (downloaded, or your .gguf file exists).
    fn local_ready(&self) -> bool {
        Config { model: self.local_model.clone(), ..self.cfg.clone() }.local_model_installed()
    }

    /// Run `work` on its own thread; it reports progress (done, total) and
    /// then its result, which `set` stores in the view. For the Test buttons,
    /// which needn't outlive the window; downloads run in Jobs.
    fn job<R: Send + 'static>(
        &mut self,
        cx: &mut Context<Self>,
        work: impl FnOnce(&mut dyn FnMut(u64, u64)) -> Result<R, String> + Send + 'static,
        set: impl Fn(&mut SettingsView, Job) + 'static,
        done: impl Fn(R) -> String + 'static,
    ) {
        enum Update<R> {
            Progress(u64, u64),
            Finished(Result<R, String>),
        }
        let (tx, rx) = async_channel::unbounded();
        std::thread::spawn(move || {
            let mut last = u64::MAX;
            let progress_tx = tx.clone();
            let mut progress = move |done: u64, total: u64| {
                let step = (done * 200).checked_div(total).unwrap_or(done >> 20);
                if step != last {
                    last = step;
                    let _ = progress_tx.send_blocking(Update::Progress(done, total));
                }
            };
            let _ = tx.send_blocking(Update::Finished(work(&mut progress)));
        });
        set(self, Job::Running(None));
        cx.spawn(async move |this, cx| {
            while let Ok(update) = rx.recv().await {
                let job = match update {
                    Update::Progress(d, t) => Job::Running(Some((d, t))),
                    Update::Finished(Ok(r)) => Job::Done(done(r)),
                    Update::Finished(Err(e)) => Job::Failed(e),
                };
                if this.update(cx, |this, cx| {
                    set(this, job);
                    cx.notify();
                })
                .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    /// Download a speech model, in Jobs: closing the window doesn't stop it.
    fn download(&mut self, id: &'static str, cx: &mut Context<Self>) {
        Jobs::start(speech_key(id), cx, move |progress| {
            models::download(id, progress, &AtomicBool::new(false)).map(|_| ()).map_err(|e| e.to_string())
        });
        cx.notify();
    }

    /// Download a diagram model, in Jobs.
    fn download_diagram(&mut self, id: &'static str, cx: &mut Context<Self>) {
        let cfg = Config { diagram_model: id.into(), ..self.cfg.clone() };
        Jobs::start(diagram_key(id), cx, move |progress| crate::cleanup_model::get_diagram_ready(&cfg, progress, &AtomicBool::new(false)));
        cx.notify();
    }

    /// Draw a small diagram with the diagram model as chosen here.
    fn draw_test(&mut self, cx: &mut Context<Self>) {
        let lf = self.engine(cx);
        self.job(
            cx,
            move |_| {
                let start = std::time::Instant::now();
                let request = Request {
                    kind: Some(diagram::Kind::Flowchart),
                    visualize: true,
                    about: "wake up, if it's raining take the bus, otherwise walk to work".into(),
                };
                let d = lf.diagram(&request).map_err(|e| e.0)?;
                // Claude couldn't draw it and a local model did: say why, not "works".
                if let Some(why) = &d.fallback {
                    return Err(why.split("; ").next().unwrap_or(why).to_string());
                }
                localflow_desktop::diagram::svg(&d.mermaid)?;
                Ok(format!("Works: drew a {} in {:.1} s", d.kind.name(), start.elapsed().as_secs_f32()))
            },
            |this, job| this.drawn = job,
            |ok| ok,
        );
    }

    /// Download the cleanup model, in Jobs.
    fn fetch(&mut self, cx: &mut Context<Self>) {
        let cfg = Config { model: self.local_model.clone(), ..self.cfg.clone() };
        Jobs::start(MODEL_KEY, cx, move |progress| crate::cleanup_model::get_ready(&cfg, progress, &AtomicBool::new(false)));
        cx.notify();
    }

    fn test(&mut self, cx: &mut Context<Self>) {
        let lf = self.engine(cx);
        self.job(
            cx,
            move |_| check_cleanup(&lf),
            |this, job| this.check = job,
            |ok| ok,
        );
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let key = self.typed_key(cx);
        let saved = write_settings(&self.cfg.config_dir, &self.changes(cx), key.as_deref());
        self.has_key |= key.is_some() && saved.is_ok();
        if saved.is_ok() {
            self.gpu_saved = self.gpu;
        }
        self.saved = match saved.and_then(|_| after_save()) {
            Ok(()) => Job::Done("Saved".into()),
            Err(e) => Job::Failed(format!("Couldn't save: {e}")),
        };
        cx.notify();
    }
}

/// The field your Anthropic API key is typed in, hidden as you type. `saved`:
/// there's a key already, and typing one replaces it.
pub(super) fn key_input(saved: bool, window: &mut Window, cx: &mut Context<InputState>) -> InputState {
    let hint = if saved { "saved (type to replace)" } else { "sk-ant-…" };
    InputState::new(window, cx).placeholder(hint).masked(true)
}

/// Save the env-file changes in `dir` and, when one was typed, your API key
/// next to it.
pub(super) fn write_settings(dir: &Path, changes: &[(&'static str, Option<String>)], key: Option<&str>) -> Result<(), String> {
    let pairs: Vec<(&str, Option<&str>)> = changes.iter().map(|(k, v)| (*k, v.as_deref())).collect();
    save_settings(dir, &pairs).and_then(|_| key.map_or(Ok(()), |k| save_anthropic_key(dir, k))).map_err(|e| e.to_string())
}

/// Clean up a few words with `lf`: what cleaned them up, or why Claude couldn't.
pub(super) fn check_cleanup(lf: &Localflow) -> Result<String, String> {
    let start = std::time::Instant::now();
    let cleaned = lf.clean_detailed("um so testing one two three", localflow_core::NO_FILES).map_err(|e| e.0)?;
    // Claude couldn't clean up: say why, not "works".
    match cleaned.verdict.split_once("Claude Haiku: ") {
        Some((_, why)) => Err(why.split("; ").next().unwrap_or(why).to_string()),
        None if lf.cfg.cleanup_haiku => Ok(format!("Works: Claude Haiku 5.5 in {:.1} s", start.elapsed().as_secs_f32())),
        None => Ok(format!("Works: {}", lf.cfg.model)),
    }
}

/// Once saved: the app where it runs from, when it isn't there yet (the
/// Linux AppImage copies itself out, a Mac app adds its login item).
pub(super) fn after_save() -> Result<(), String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?.display().to_string();
    let linux = cfg!(target_os = "linux") && std::env::var_os("APPIMAGE").is_some();
    // Not from the disk image or Gatekeeper's temporary copy of a downloaded
    // app (/private/var/.../AppTranslocation/...): neither is there after a restart.
    let mac = cfg!(target_os = "macos") && me.contains(".app/Contents/MacOS/") && !me.starts_with("/Volumes/")
        && !me.contains("/AppTranslocation/");
    if linux || mac {
        crate::setup::install_app(false)?;
    }
    Ok(())
}

/// A download's state in Jobs, as the settings show it.
fn download_job(key: &str, cx: &App) -> Job {
    match Jobs::get(key, cx) {
        None => Job::Idle,
        Some(jobs::Job::Running(done, total)) => Job::Running(Some((done, total))),
        Some(jobs::Job::Done) => Job::Done("Downloaded".into()),
        Some(jobs::Job::Failed(e)) => Job::Failed(e),
    }
}

fn mb(bytes: u64) -> String {
    format!("{:.0} MB", bytes as f64 / 1e6)
}

fn percent((done, total): (u64, u64)) -> f32 {
    if total == 0 { 0. } else { done as f32 * 100. / total as f32 }
}

/* ------------------------------------------------------------- pieces */

fn icon(name: &str, size: f32, color: Hsla) -> Svg {
    svg().path(SharedString::from(format!("icons/{name}.svg"))).size(px(size)).flex_none().text_color(color)
}

/// The Anthropic API key's field: its label, and where the key is typed.
pub(super) fn key_row(key: &Entity<InputState>, p: &Palette) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(16.))
        .child(div().w(px(64.)).flex_none().text_size(px(13.)).text_color(p.dim).child("API key"))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h(px(36.))
                .flex()
                .items_center()
                .px(px(16.))
                .rounded_full()
                .bg(p.muted)
                .text_size(px(14.))
                .child(Input::new(key).appearance(false).mask_toggle()),
        )
}

/// The small print under the API key's field.
pub(super) fn key_note(note: &'static str, p: &Palette) -> Div {
    div().text_size(px(12.)).line_height(px(17.)).text_color(p.dim).child(note)
}

/// The Anthropic API key's field, with a note on what it's used for.
fn key_field(key: &Entity<InputState>, note: &'static str, p: &Palette) -> Div {
    div().flex().flex_col().gap(px(8.)).child(key_row(key, p)).child(key_note(note, p))
}

/// Rows between dashed lines, with a dashed line between each.
fn rows(items: Vec<AnyElement>, p: &Palette) -> Div {
    let rail = p.rail;
    let mut list = div().flex().flex_col().w_full().child(look::dashes(false, rail));
    for item in items {
        list = list.child(item).child(look::dashes(false, rail));
    }
    list
}

/// A setting: what it is (and a hint) on the left, its control on the right.
fn setting(title: &str, hint: Option<&str>, control: impl IntoElement, p: &Palette) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(16.))
        .px(px(24.))
        .py(px(14.))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(3.))
                .child(div().text_size(px(14.)).font_weight(FontWeight::MEDIUM).text_color(p.fg).child(title.to_string()))
                .children(hint.map(|h| div().text_size(px(12.)).line_height(px(17.)).text_color(p.dim).child(h.to_string()))),
        )
        .child(div().flex_none().child(control))
        .into_any_element()
}

/// A select that is the pill itself: tonal and borderless, its text centred.
fn select(state: &Choice, p: &Palette) -> Select<SearchableVec<SharedString>> {
    Select::new(state).appearance(false).small().w_full().h(px(36.)).pl(px(16.)).pr(px(14.)).rounded_full().bg(p.muted).text_size(px(14.))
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

/// A job's state in a line: progress, done, or what went wrong.
fn status(job: &Job, p: &Palette) -> Option<Div> {
    match job {
        Job::Idle => None,
        Job::Running(Some(progress)) if progress.1 > 0 => Some(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(progress_bar(percent(*progress) / 100., p))
                .child(mono(format!("{} of {}", mb(progress.0), mb(progress.1)), p)),
        ),
        Job::Running(_) => Some(div().text_size(px(12.)).text_color(p.dim).child("Working…")),
        Job::Done(text) => {
            Some(div().flex().items_center().gap(px(6.)).text_size(px(12.)).text_color(p.primary).child(icon("check", 13., p.primary)).child(text.clone()))
        }
        Job::Failed(text) => Some(div().text_size(px(12.)).text_color(p.record).child(text.clone())),
    }
}

/* ------------------------------------------------------------ sections */

impl SettingsView {
    fn speech(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let hover = p.hover;
        let items = models::MODELS
            .iter()
            .enumerate()
            .map(|(i, model)| {
                let id = model.id;
                let selected = self.speech_model == id;
                let job = download_job(&speech_key(id), cx);
                let action: AnyElement = if models::installed(id) {
                    mono("Downloaded", p).into_any_element()
                } else if let job @ Job::Running(_) = &job {
                    status(job, p).map_or_else(|| div().into_any_element(), |d| d.into_any_element())
                } else {
                    look::secondary_button(SharedString::from(format!("get-{id}")), "Download", true, p)
                        .on_click(cx.listener(move |this, _, _, cx| this.download(id, cx)))
                        .into_any_element()
                };
                div()
                    .id(SharedString::from(format!("model-{id}")))
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .px(px(24.))
                    .py(px(10.))
                    .cursor_pointer()
                    .when(selected, |d| d.bg(p.tint))
                    .when(!selected, |d| d.hover(move |s| s.bg(hover)))
                    .child(look::chosen_line(("speech-chosen", i), selected, p))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .gap(px(10.))
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(if selected { p.fg } else { p.fg.opacity(0.75) })
                                            .child(model.name),
                                    )
                                    .child(mono(format!("{} MB", model.size_mb()), p))
                                    .when(model.id == models::recommended(self.gpu).id, |d| {
                                        d.child(div().text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(p.primary).child("Recommended"))
                                    }),
                            )
                            .child(div().text_size(px(12.)).text_color(p.dim).child(model.note))
                            .children(if let Job::Failed(e) = &job { Some(div().text_size(px(12.)).text_color(p.record).child(e.clone())) } else { None }),
                    )
                    .child(action)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.speech_model = id;
                        // (Jobs doesn't start one that's running.)
                        if !models::installed(id) {
                            this.download(id, cx);
                        }
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        let options = look::band(
            vec![
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .w_full()
                    .px(px(24.))
                    .py(px(14.))
                    .child(div().text_size(px(14.)).font_weight(FontWeight::MEDIUM).text_color(p.fg).child("Microphone"))
                    // The list wider than the pill: a headset's name is often long.
                    .child(div().w(px(160.)).child(select(&self.mic, p).menu_width(px(280.))))
                    .into_any_element(),
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .w_full()
                    .px(px(24.))
                    .py(px(14.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(div().text_size(px(14.)).font_weight(FontWeight::MEDIUM).text_color(p.fg).child("Use the GPU"))
                            .child(div().text_size(px(12.)).text_color(p.dim).child("Off uses only the CPU")),
                    )
                    .child(Switch::new("gpu").checked(self.gpu).on_click(cx.listener(|this, checked, _, cx| {
                        this.gpu = *checked;
                        cx.notify();
                    })))
                    .into_any_element(),
            ],
            p,
        );
        div().flex().flex_col().gap(px(20.)).pt(px(20.)).child(rows(items, p)).child(options)
    }

    fn cleanup(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let hover = p.hover;
        let choices = [
            (false, MODEL.id, format!("{} MB", MODEL.size_mb()), "localflow's own model. It runs on this computer: nothing leaves your machine"),
            (true, "Claude Haiku 5.5", "API".to_string(), "The best cleanup, with your Anthropic API key. What you say is sent to Anthropic"),
        ];
        let items = choices
            .into_iter()
            .enumerate()
            .map(|(i, (haiku, name, size, note))| {
                let selected = self.cleanup_haiku == haiku;
                let action = haiku.then(|| mono(if self.has_key { "Key saved" } else { "Needs a key" }, p));
                div()
                    .id(("cleanup", i))
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .px(px(24.))
                    .py(px(10.))
                    .cursor_pointer()
                    .when(selected, |d| d.bg(p.tint))
                    .when(!selected, |d| d.hover(move |s| s.bg(hover)))
                    .child(look::chosen_line(("cleanup-chosen", i), selected, p))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .gap(px(10.))
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(if selected { p.fg } else { p.fg.opacity(0.75) })
                                            .child(name),
                                    )
                                    .child(mono(size, p)),
                            )
                            .child(div().text_size(px(12.)).text_color(p.dim).child(note)),
                    )
                    .children(action)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.cleanup_haiku = haiku;
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        let key = self.cleanup_haiku.then(|| {
            key_field(
                &self.anthropic_key,
                "From console.anthropic.com, kept on this computer, readable only by you. Each dictation's transcript \
                 is sent to Anthropic; without a connection, localflow's model cleans it up here.",
                p,
            )
        });
        let ready = !self.cleanup_haiku || self.has_key || self.typed_key(cx).is_some();
        let busy = matches!(self.check, Job::Running(_));
        let test = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                look::secondary_button("test", if busy { "Testing…" } else { "Test" }, ready && !busy, p)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if ready && !busy {
                            this.test(cx);
                        }
                    })),
            )
            .children(status(&self.check, p));
        div()
            .flex()
            .flex_col()
            .pt(px(20.))
            .child(rows(items, p))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .px(px(24.))
                    .pt(px(18.))
                    .pb(px(24.))
                    .children(key)
                    .child(self.local_settings(p, cx))
                    .child(test),
            )
    }

    fn local_settings(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let ready = self.local_ready();
        let ours = self.local_model == MODEL.id;
        let (dot, text) = match (ready, ours) {
            (true, true) => (p.primary, format!("{} is downloaded", MODEL.name)),
            (true, false) => (p.primary, format!("Using {}", self.local_model)),
            (false, true) => (p.faint, format!("{} isn't downloaded yet", MODEL.name)),
            (false, false) => (p.record, format!("{} doesn't exist", self.local_model)),
        };
        let fetch = download_job(MODEL_KEY, cx);
        let busy = matches!(fetch, Job::Running(_));
        let status_line = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(px(13.))
            .text_color(p.fg)
            .child(div().size(px(8.)).rounded_full().bg(dot))
            .child(text)
            .when(!ready && ours, |d| {
                d.child(div().flex_1()).child(
                    look::secondary_button("get-model", if busy { "Downloading…" } else { "Download" }, !busy, p)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !busy {
                                this.fetch(cx);
                            }
                        })),
                )
            });
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(status_line)
            .when(ours, |d| d.child(mono(format!("{} MB, runs inside localflow{}", MODEL.size_mb(), if cfg!(any(target_os = "macos", feature = "vulkan")) { ", on the GPU when there is one" } else { ", on the CPU for now" }), p)))
            .children(status(&fetch, p))
    }

    fn visualize(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let about = div()
            .flex()
            .flex_col()
            .w_full()
            .gap(px(6.))
            .px(px(24.))
            .py(px(16.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).text_color(p.fg).child("Visualize"))
                    .child(
                        div()
                            .px(px(7.))
                            .py(px(1.))
                            .rounded_full()
                            .bg(p.tint)
                            .text_size(px(11.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.primary)
                            .child("Beta"),
                    ),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .text_color(p.dim)
                    .child("Start a dictation with “visualize”, “draw a flowchart of” or “make a mind map of”, then describe it. \
                            Chats and documents get a picture; editors and terminals get Mermaid."),
            )
            .into_any_element();
        let hover = p.hover;
        let choices = std::iter::once(("off", "Off", 0, "A dictation that asks for a diagram is pasted as text"))
            .chain(diagram::MODELS.iter().map(|m| {
                let note = if m.id == diagram::MODELS[0].id {
                    "Good diagrams, quickly: under a second on a graphics card"
                } else {
                    "Better diagrams, for twice the memory and time"
                };
                (m.id, m.name, m.size_mb(), note)
            }))
            .chain(std::iter::once((
                diagram::HAIKU,
                "Claude Haiku 5.5",
                0,
                "The best diagrams, with your Anthropic API key. What you describe is sent to Anthropic",
            )));
        let items = choices
            .enumerate()
            .map(|(i, (id, name, size, note))| {
                let selected = self.diagram_model == id;
                let (model, api) = (id != "off", id == diagram::HAIKU);
                let here = !model || api || Config { diagram_model: id.into(), ..self.cfg.clone() }.diagram_model_installed();
                let job = download_job(&diagram_key(id), cx);
                let action: AnyElement = if !model {
                    div().into_any_element()
                } else if api {
                    mono(if self.has_key { "Key saved" } else { "Needs a key" }, p).into_any_element()
                } else if here {
                    mono("Downloaded", p).into_any_element()
                } else if let job @ Job::Running(_) = &job {
                    status(job, p).map_or_else(|| div().into_any_element(), |d| d.into_any_element())
                } else {
                    look::secondary_button(SharedString::from(format!("get-{id}")), "Download", true, p)
                        .on_click(cx.listener(move |this, _, _, cx| this.download_diagram(id, cx)))
                        .into_any_element()
                };
                div()
                    .id(SharedString::from(format!("diagram-{id}")))
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .px(px(24.))
                    .py(px(10.))
                    .cursor_pointer()
                    .when(selected, |d| d.bg(p.tint))
                    .when(!selected, |d| d.hover(move |s| s.bg(hover)))
                    .child(look::chosen_line(("diagram-chosen", i), selected, p))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .gap(px(10.))
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(if selected { p.fg } else { p.fg.opacity(0.75) })
                                            .child(name),
                                    )
                                    .when(model, |d| d.child(mono(if api { "API".to_string() } else { format!("{size} MB") }, p))),
                            )
                            .child(div().text_size(px(12.)).text_color(p.dim).child(note))
                            .children(if let Job::Failed(e) = &job { Some(div().text_size(px(12.)).text_color(p.record).child(e.clone())) } else { None }),
                    )
                    .child(action)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.diagram_model = id.into();
                        if model && !api && !here {
                            this.download_diagram(id, cx);
                        }
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        // A .gguf file of your own, from the env file.
        let haiku = self.diagram_model == diagram::HAIKU;
        let custom = (self.diagram_model != "off" && !haiku && !diagram::MODELS.iter().any(|m| m.id == self.diagram_model))
            .then(|| mono(format!("Using {}", self.diagram_model), p));
        let key = haiku.then(|| {
            key_field(
                &self.anthropic_key,
                "From console.anthropic.com, kept on this computer, readable only by you. Only a dictation that asks \
                 for a diagram is sent; without a connection, a model downloaded here draws it.",
                p,
            )
        });
        let ready = if haiku {
            self.has_key || self.typed_key(cx).is_some() || self.cfg.local_diagram_model().is_some()
        } else {
            Config { diagram_model: self.diagram_model.clone(), ..self.cfg.clone() }.diagram_model_installed()
        };
        let busy = matches!(self.drawn, Job::Running(_));
        let test = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                look::secondary_button("draw-test", if busy { "Drawing…" } else { "Test" }, ready && !busy, p)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if ready && !busy {
                            this.draw_test(cx);
                        }
                    })),
            )
            .children(status(&self.drawn, p));
        div()
            .flex()
            .flex_col()
            .pt(px(20.))
            .child(look::band(vec![about], p))
            .child(div().pt(px(20.)).child(rows(items, p)))
            .child(div().flex().flex_col().gap(px(14.)).px(px(24.)).pt(px(18.)).pb(px(24.)).children(custom).children(key).child(test))
    }

    fn dictation(&self, p: &Palette, window: &Window, cx: &mut Context<Self>) -> Div {
        let this = cx.entity();
        let submit_options: Vec<(&'static str, SharedString)> =
            SUBMIT.iter().map(|(label, v)| (*v, SharedString::from(if *v == "said" { "When you say “send it”" } else { label }))).collect();
        let submit = look::chips(
            "submit",
            &submit_options,
            self.submit,
            move |v, _, cx| {
                this.update(cx, |this, cx| {
                    this.submit = v;
                    cx.notify();
                })
            },
            p,
            window,
        );
        let stacked = |title: &str, hint: &str, control: AnyElement| {
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .px(px(24.))
                .py(px(14.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(div().text_size(px(14.)).font_weight(FontWeight::MEDIUM).text_color(p.fg).child(title.to_string()))
                        .child(div().text_size(px(12.)).text_color(p.dim).child(hint.to_string())),
                )
                .child(control)
                .into_any_element()
        };
        div().pt(px(20.)).child(rows(
            vec![
                stacked("Send prompts to coding agents", "Press Enter after pasting into Claude Code, Codex and the like", submit),
                setting(
                    "Keep a history",
                    Some("What you said and what went out, on this computer only"),
                    Switch::new("history").checked(self.history).on_click(cx.listener(|this, checked, _, cx| {
                        this.history = *checked;
                        cx.notify();
                    })),
                    p,
                ),
            ],
            p,
        ))
    }

    fn keys(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        if cfg!(target_os = "linux") {
            let bindings = super::onboarding::bindings(true);
            let copy = bindings.clone();
            return div()
                .flex()
                .flex_col()
                .gap(px(16.))
                .px(px(24.))
                .pt(px(24.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(16.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(13.))
                                .line_height(px(20.))
                                .text_color(p.dim)
                                .child("Your compositor owns the keys, so nothing runs between dictations. On Hyprland, add these to ~/.config/hypr/bindings.lua:"),
                        )
                        .child(look::secondary_button("copy-bindings", if self.copied { "Copied" } else { "Copy" }, true, p).on_click(cx.listener(
                            move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                                this.copied = true;
                                cx.notify();
                            },
                        ))),
                )
                .child(
                    div()
                        .rounded(px(10.))
                        .bg(p.muted)
                        .px(px(16.))
                        .py(px(14.))
                        .font_family(look::MONO)
                        .text_size(px(11.))
                        .line_height(px(19.))
                        .text_color(p.fg.opacity(0.8))
                        .overflow_hidden()
                        .children(bindings.lines().map(|l| div().whitespace_nowrap().child(l.to_string()))),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(18.))
                        .text_color(p.dim)
                        .child("F10 dictates raw (the words as heard), F8 learns from a fix. On other desktops, bind keys to “localflow toggle”, or “localflow start” on press and “localflow stop” on release."),
                );
        }
        let mac = cfg!(target_os = "macos");
        let caps = |keys: &[(&'static str, &'static str, bool)]| {
            div().flex().gap(px(6.)).children(keys.iter().map(|(glyph, label, wide)| look::keycap(glyph, label, *wide, false, p))).into_any_element()
        };
        let (dictate, learn): (look::Keys, look::Keys) = if mac {
            (&[("option", "option", false), ("arrow-big-up", "shift", false), ("", "space", true)], &[("option", "option", false), ("arrow-big-up", "shift", false), ("", "L", false)])
        } else {
            (&[("", "Ctrl", false), ("", "Shift", false), ("", "Space", true)], &[("", "Ctrl", false), ("", "Alt", false), ("", "Space", true)])
        };
        div().pt(px(20.)).child(rows(
            vec![
                setting("Dictate", Some("Hold the keys and talk, or tap them, talk, and tap again"), caps(dictate), p),
                setting("Learn from a fix", Some("Select the sentence you fixed, then press these"), caps(learn), p),
                setting("Cancel", Some("While you dictate: nothing is pasted"), caps(&[("", "esc", false)]), p),
            ],
            p,
        ))
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(window);
        let this = cx.entity();
        let tabs = look::chips(
            "tabs",
            &[
                (Section::Speech, "Speech".into()),
                (Section::Cleanup, "Cleanup".into()),
                (Section::Visualize, "Visualize".into()),
                (Section::Dictation, "Dictation".into()),
                (Section::Keys, "Keys".into()),
            ],
            self.tab,
            move |tab, _, cx| {
                this.update(cx, |this, cx| {
                    this.tab = tab;
                    cx.notify();
                })
            },
            &p,
            window,
        );
        let content = match self.tab {
            Section::Speech => self.speech(&p, cx),
            Section::Cleanup => self.cleanup(&p, cx),
            Section::Visualize => self.visualize(&p, cx),
            Section::Dictation => self.dictation(&p, window, cx),
            Section::Keys => self.keys(&p, cx),
        };
        let ready = models::installed(self.speech_model);
        let footer_status = Self::footer_status(&self.saved, ready, &p);
        let rail = p.rail;
        let tab_index = self.tab as usize;
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.bg)
            .text_color(p.fg)
            .font_family(look::SANS)
            .text_size(px(14.))
            .child(div().flex_none().h(px(48.)).flex().items_center().justify_center().child(tabs))
            .child(look::dashes(false, rail))
            .child(
                div().flex_1().min_h_0().flex().justify_center().overflow_hidden().child(
                    div()
                        .relative()
                        .w(px(COLUMN))
                        .h_full()
                        .child(div().absolute().top_0().bottom_0().left_0().child(look::dashes(true, rail)))
                        .child(div().absolute().top_0().bottom_0().right_0().child(look::dashes(true, rail)))
                        .child(
                            div()
                                .id("settings-scroll")
                                .relative()
                                .size_full()
                                .overflow_y_scroll()
                                .child(content)
                                .with_animation(
                                    ("settings-tab", tab_index),
                                    Animation::new(std::time::Duration::from_millis(320)).with_easing(ease_out_quint()),
                                    |el, t| el.opacity(t).top(px((1. - t) * 6.)),
                                ),
                        ),
                ),
            )
            .child(look::dashes(false, rail))
            .child(
                div()
                    .flex_none()
                    .h(px(64.))
                    .px(px(24.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(footer_status))
                    .child(look::primary_button("save", "Save", true, &p).on_click(cx.listener(|this, _, _, cx| this.save(cx)))),
            )
    }
}

impl SettingsView {
    fn footer_status(saved: &Job, ready: bool, p: &Palette) -> Div {
        if let Some(line) = status(saved, p) {
            return line;
        }
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(px(12.))
            .text_color(p.dim)
            .child(div().size(px(7.)).rounded_full().bg(if ready { p.primary } else { p.record }))
            .child(if ready { "Speech model ready" } else { "Download a speech model" })
    }
}

#[cfg(test)]
mod tests {
    use super::mic_rows;
    use localflow_speech::Microphone;

    #[test]
    fn microphone_rows() {
        let mic = |id: &str, name: &str| Microphone { id: id.into(), name: name.into(), default: false };
        // Shown by name, saved by id (PipeWire's node name on Linux).
        let mics = || vec![mic("MacBook Pro Microphone", "MacBook Pro Microphone"), mic("alsa_input.usb-Jabra", "Jabra Evolve2 65")];
        let rows = |saved| mic_rows(saved, mics()).into_iter().map(|(l, m)| (l.to_string(), m)).collect::<Vec<_>>();
        let row = |l: &str, m: Option<&str>| (l.to_string(), m.map(String::from));
        let there = vec![
            row("System default", None),
            row("MacBook Pro Microphone", Some("MacBook Pro Microphone")),
            row("Jabra Evolve2 65", Some("alsa_input.usb-Jabra")),
        ];
        assert_eq!(rows(None), there);
        assert_eq!(rows(Some("alsa_input.usb-Jabra")), there);
        // Unplugged: still there, so Save keeps it.
        let mut unplugged = there.clone();
        unplugged.push(row("AirPods Pro (not available)", Some("AirPods Pro")));
        assert_eq!(rows(Some("AirPods Pro")), unplugged);
        // An id with spaces around it is the saved one (trimmed), not missing.
        let spaced = mic_rows(Some("alsa_input.usb-Jabra"), vec![mic("alsa_input.usb-Jabra  ", "Jabra Evolve2 65")]);
        assert_eq!(spaced.into_iter().map(|(_, m)| m).collect::<Vec<_>>(), vec![None, Some("alsa_input.usb-Jabra".to_string())]);
    }
}
