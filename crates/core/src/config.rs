//! Settings: LOCALFLOW_* variables, also read from the env file the settings
//! window writes (~/.config/localflow/env, %APPDATA%\localflow\env, one
//! VAR=value per line). A variable set in the environment wins.
//!
//! ```text
//! LOCALFLOW_CLEANUP       what cleans up: local (localflow's model on this computer, the
//!                         default) or claude-haiku-5-5 (with your Anthropic API key; the local
//!                         model steps in when Claude can't be reached)
//! LOCALFLOW_MODEL         the local cleanup model: localflow-clean (the default) or a .gguf file
//! LOCALFLOW_CLEANUP_GPU   off to clean up on the CPU (default: the GPU when there is one)
//! LOCALFLOW_SPEECH_MODEL  speech model id (see `localflow models`; default: the recommended one)
//! LOCALFLOW_SPEECH_GPU    off to transcribe on the CPU (default: the GPU when there is one)
//! LOCALFLOW_MIC           the microphone to record (see `localflow mics`: a PipeWire source's
//!                         node name on Linux, else the device's name; default: the system's)
//! LOCALFLOW_SUBMIT        in a coding agent, press Enter after pasting: said (when you end
//!                         with "send it", the default), always, or never
//! LOCALFLOW_HISTORY       off to keep no history of what you dictated (default: the last 200,
//!                         for `localflow history`)
//! LOCALFLOW_DIAGRAM_MODEL what draws a diagram you ask for ("visualize …"): qwen3.5-2b (the
//!                         default), qwen3.5-4b, claude-haiku-5-5 (with your Anthropic API
//!                         key), a .gguf file, or off
//! LOCALFLOW_ANTHROPIC_API_KEY  the key for claude-haiku-5-5, cleanup and diagrams (else ANTHROPIC_API_KEY, else the
//!                         anthropic_api_key file the settings save, readable only by you)
//! ```

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::agent::Submit;
use crate::local::{MODEL, models_dir};

#[derive(Debug, Clone)]
pub struct Config {
    /// Clean up with Claude Haiku 5.5 (your API key) instead of on this computer.
    pub cleanup_haiku: bool,
    /// The local cleanup model: localflow-clean or a .gguf file.
    pub model: String,
    /// Run the cleanup model on the GPU when there is one.
    pub cleanup_gpu: bool,
    /// The speech model's id, or None for the recommended one.
    pub speech_model: Option<String>,
    /// Transcribe on the GPU when there is one.
    pub speech_gpu: bool,
    /// The microphone's name, or None for the system's default.
    pub mic: Option<String>,
    /// When a prompt dictated into a coding agent is sent.
    pub submit: Submit,
    /// Keep what you said and what went out, for `localflow history`.
    pub history: bool,
    /// The model that draws diagrams: an id from `diagram::MODELS`,
    /// `diagram::HAIKU`, a .gguf file, or "off" (a dictation that asks for one
    /// is a dictation).
    pub diagram_model: String,
    /// Your Anthropic API key, for cleaning up and drawing with Claude Haiku.
    pub anthropic_key: Option<Secret>,
    /// Where the env file, your learned words.txt and your snippets.txt live.
    pub config_dir: PathBuf,
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

pub fn home() -> PathBuf {
    PathBuf::from(env(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).unwrap_or_default())
}

pub fn config_dir() -> PathBuf {
    let base = if cfg!(windows) {
        PathBuf::from(env("APPDATA").unwrap_or_default())
    } else {
        env("XDG_CONFIG_HOME").filter(|d| !d.is_empty()).map(PathBuf::from).unwrap_or_else(|| home().join(".config"))
    };
    base.join("localflow")
}

fn off(value: Option<String>) -> bool {
    matches!(value.map(|v| v.trim().to_lowercase()).as_deref(), Some("off" | "0" | "no" | "false"))
}

/// Whether the GPU is used when the setting doesn't say: yes, except on an
/// Intel Mac, where Metal is slower than the CPU (or crashes) on the
/// integrated GPUs those have.
pub const GPU_DEFAULT: bool = !cfg!(all(target_os = "macos", target_arch = "x86_64"));

/// A GPU setting: on/off as said, else the default.
fn gpu(value: Option<String>) -> bool {
    match value {
        Some(v) if !v.trim().is_empty() => !off(Some(v)),
        _ => GPU_DEFAULT,
    }
}

fn read_env_file(path: &Path) -> HashMap<String, String> {
    let Ok(text) = std::fs::read_to_string(path) else { return HashMap::new() };
    text.lines()
        .filter_map(|line| line.trim().split_once('='))
        .filter(|(k, _)| k.starts_with("LOCALFLOW_"))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

impl Config {
    pub fn from_env() -> Config {
        Config::from_vars(&env, config_dir())
    }

    /// `get` reads a variable (the environment, or a test's); the env file in
    /// `dir` fills in the ones it doesn't have.
    pub fn from_vars(get: &dyn Fn(&str) -> Option<String>, dir: PathBuf) -> Config {
        let file = read_env_file(&dir.join("env"));
        let var = |k: &str| get(k).or_else(|| file.get(k).cloned());
        // An Ollama model name from before localflow ran its own model means ours.
        let model = var("LOCALFLOW_MODEL").map(|m| m.trim().to_string()).filter(|m| m.ends_with(".gguf"));
        Config {
            cleanup_haiku: var("LOCALFLOW_CLEANUP").is_some_and(|c| c.trim() == crate::diagram::HAIKU),
            cleanup_gpu: gpu(var("LOCALFLOW_CLEANUP_GPU")),
            speech_model: var("LOCALFLOW_SPEECH_MODEL").map(|m| m.trim().to_string()).filter(|m| !m.is_empty()),
            speech_gpu: gpu(var("LOCALFLOW_SPEECH_GPU")),
            mic: var("LOCALFLOW_MIC").map(|m| m.trim().to_string()).filter(|m| !m.is_empty()),
            submit: Submit::parse(var("LOCALFLOW_SUBMIT").as_deref()),
            history: !off(var("LOCALFLOW_HISTORY")),
            diagram_model: match var("LOCALFLOW_DIAGRAM_MODEL").map(|m| m.trim().to_string()) {
                Some(m) if off(Some(m.clone())) => "off".into(),
                Some(m) if m.ends_with(".gguf") || m == crate::diagram::HAIKU || crate::diagram::MODELS.iter().any(|d| d.id == m) => m,
                _ => crate::diagram::MODELS[0].id.into(),
            },
            model: model.unwrap_or_else(|| MODEL.id.into()),
            anthropic_key: var("LOCALFLOW_ANTHROPIC_API_KEY")
                .or_else(|| get("ANTHROPIC_API_KEY"))
                .or_else(|| std::fs::read_to_string(dir.join(KEY_FILE)).ok())
                .map(|k| k.trim().to_string())
                .filter(|k| !k.is_empty())
                .map(Secret),
            config_dir: dir,
        }
    }

    /// Your own vocabulary: learning from your fixes adds to it.
    pub fn user_words(&self) -> PathBuf {
        self.config_dir.join("words.txt")
    }

    /// Your snippets: what to paste when a dictation is only a trigger.
    pub fn user_snippets(&self) -> PathBuf {
        self.config_dir.join("snippets.txt")
    }

    /// The local model's file: ours in the models folder, or the .gguf named.
    pub fn model_file(&self) -> PathBuf {
        if self.model == MODEL.id { models_dir().join(MODEL.file) } else { PathBuf::from(&self.model) }
    }
}

/// A secret: shown as such in logs and debug output, never its value.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("Secret(…)")
    }
}

/// Where the settings keep your Anthropic API key, next to the env file.
const KEY_FILE: &str = "anthropic_api_key";

/// Save your Anthropic API key where Config reads it, readable only by you.
/// An empty key removes it.
pub fn save_anthropic_key(dir: &Path, key: &str) -> std::io::Result<()> {
    let path = dir.join(KEY_FILE);
    if key.trim().is_empty() {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    std::fs::create_dir_all(dir)?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    std::io::Write::write_all(&mut options.open(&path)?, format!("{}\n", key.trim()).as_bytes())
}

/// Change settings in the env file in `dir`: each (VAR, Some(value)) is set,
/// each (VAR, None) removed. Other lines, comments included, stay as they are.
pub fn save_settings(dir: &Path, changes: &[(&str, Option<&str>)]) -> std::io::Result<()> {
    let path = dir.join("env");
    let old = std::fs::read_to_string(&path).unwrap_or_default();
    let mut lines: Vec<String> = old
        .lines()
        .filter(|line| !changes.iter().any(|(k, _)| line.trim().split_once('=').is_some_and(|(name, _)| name == *k)))
        .map(String::from)
        .collect();
    lines.extend(changes.iter().filter_map(|(k, v)| v.map(|v| format!("{k}={v}"))));
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join("env.tmp");
    std::fs::write(&tmp, lines.join("\n") + "\n")?;
    std::fs::rename(&tmp, &path)
}
