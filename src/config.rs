//! User configuration. Same file and keys as the Python version, so both can share it:
//! Linux `~/.config/hey-listen/config.toml`, macOS `~/Library/Application Support/hey-listen/config.toml`.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use toml_edit::{DocumentMut, Item, Table, value};

#[cfg(target_os = "macos")]
pub const DEFAULT_HOTKEY: &str = "KEY_RIGHTALT"; // Right Option
#[cfg(not(target_os = "macos"))]
pub const DEFAULT_HOTKEY: &str = "KEY_RIGHTCTRL";
#[cfg(target_os = "macos")]
pub const DEFAULT_PASTE_KEY: &str = "cmd+v";
#[cfg(not(target_os = "macos"))]
pub const DEFAULT_PASTE_KEY: &str = "shift+insert";

/// The config file written on first run, with this OS's hotkey and paste key.
pub fn default_config() -> String {
    DEFAULT_CONFIG_TEMPLATE
        .replace("{hotkey}", DEFAULT_HOTKEY)
        .replace("{paste_key}", DEFAULT_PASTE_KEY)
}

const DEFAULT_CONFIG_TEMPLATE: &str = r#"# hey-listen configuration

# Key to hold while speaking, or several joined with + (KEY_LEFTCTRL+KEY_LEFTALT).
# Double-tap it for hands-free mode (tap once more to stop).
# Find names with: hey-listen list-keys
hotkey = "{hotkey}"

# Recordings shorter than this are ignored (accidental taps).
min_duration = 0.35

[hands_free]
# Hands-free mode finishes by itself after this many seconds without speech, so a
# recording started by accident does not run forever. 0 = never.
silence_timeout = 30.0
# ...and after this many seconds in total. 0 = no limit.
max_duration = 600.0

[whisper]
model = "large-v3-turbo"   # tiny, base, small, medium, large-v3, large-v3-turbo
device = "cuda"            # GPU (Vulkan/Metal) for anything but "cpu"
compute_type = "int8"      # float16 = full-size model; int8 = q8_0 (same quality, half the size)
language = "en"            # "" to auto-detect
# Words Whisper tends to get wrong: names, jargon, product names.
vocabulary = []

[cleanup]
# LLM pass to strip filler words, fix punctuation and apply self-corrections.
enabled = false
# "builtin" runs a small model inside hey-listen, downloaded the first time.
# "ollama" asks an Ollama server instead.
backend = "builtin"
# How the cleaned text should read: "standard" keeps your wording, "professional"
# writes it as you would at work, "casual" as you would in a chat.
style = "standard"
# For builtin: granite4-micro, gemma3-4b, ministral3-3b, llama3.2-3b (2 to 2.5 GB
# each) or qwen2.5-1.5b (1 GB), or the path of any chat model in GGUF format.
builtin_model = "granite4-micro"
# For ollama: where it runs, and which of its models to use.
ollama_url = "http://localhost:11434"
model = "qwen2.5:7b-instruct"
# Seconds to wait for the model before pasting the transcript as it is.
timeout = 8.0

[output]
# Paste key sent after copying. On Linux, shift+insert works in terminals and GUI
# apps; on macOS use cmd+v.
paste_key = "{paste_key}"
append_space = true
restore_clipboard = true
# macOS: if no text field has focus, do not paste; show a notice to click instead,
# which copies the text.
check_focus = true

[sounds]
enabled = true

[ui]
# Local dashboard at http://127.0.0.1:<port>
enabled = true
port = 7777
# Status icon (macOS menu bar; Linux tray, which on GNOME needs the AppIndicator
# extension) and, on macOS, an on-screen marker while recording.
indicator = true

[updates]
# Look for a new release once a day and say so (Linux; the macOS app uses Sparkle).
check = true
"#;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub hotkey: String,
    pub min_duration: f64,
    pub hands_free: HandsFreeConfig,
    pub whisper: WhisperConfig,
    pub cleanup: CleanupConfig,
    pub output: OutputConfig,
    pub sounds: SoundsConfig,
    pub ui: UiConfig,
    pub updates: UpdatesConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct HandsFreeConfig {
    pub silence_timeout: f64,
    pub max_duration: f64,
}

impl Default for HandsFreeConfig {
    fn default() -> Self {
        Self {
            silence_timeout: 30.0,
            max_duration: 600.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct WhisperConfig {
    pub model: String,
    pub device: String,
    pub compute_type: String,
    pub language: String,
    pub vocabulary: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct CleanupConfig {
    pub enabled: bool,
    pub backend: CleanupBackend,
    pub style: CleanupStyle,
    /// For the built-in backend: a name from `cleanup::BUILTIN_MODELS` or a .gguf path.
    pub builtin_model: String,
    pub ollama_url: String,
    /// For Ollama: the model's name there.
    pub model: String,
    pub timeout: f64,
}

/// The tone of the cleaned text. The order is the order of the worked examples
/// in `cleanup::EXAMPLES`.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum CleanupStyle {
    #[default]
    Standard,
    Professional,
    Casual,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum CleanupBackend {
    /// llama.cpp in the `hey-listen-llm` helper process.
    #[default]
    Builtin,
    Ollama,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct OutputConfig {
    pub paste_key: String,
    pub append_space: bool,
    pub restore_clipboard: bool,
    pub check_focus: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct SoundsConfig {
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct UiConfig {
    pub enabled: bool,
    pub port: u16,
    pub indicator: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct UpdatesConfig {
    pub check: bool,
}

impl Default for UpdatesConfig {
    fn default() -> Self {
        Self { check: true }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            hotkey: DEFAULT_HOTKEY.into(),
            min_duration: 0.35,
            hands_free: HandsFreeConfig::default(),
            whisper: WhisperConfig::default(),
            cleanup: CleanupConfig::default(),
            output: OutputConfig::default(),
            sounds: SoundsConfig::default(),
            ui: UiConfig::default(),
            updates: UpdatesConfig::default(),
        }
    }
}

impl Default for WhisperConfig {
    fn default() -> Self {
        Self {
            model: "large-v3-turbo".into(),
            device: "cuda".into(),
            compute_type: "int8".into(),
            language: "en".into(),
            vocabulary: vec![],
        }
    }
}

impl Default for CleanupConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            backend: CleanupBackend::Builtin,
            style: CleanupStyle::Standard,
            builtin_model: "granite4-micro".into(),
            ollama_url: "http://localhost:11434".into(),
            model: "qwen2.5:7b-instruct".into(),
            timeout: 8.0,
        }
    }
}

impl Default for OutputConfig {
    fn default() -> Self {
        Self {
            paste_key: DEFAULT_PASTE_KEY.into(),
            append_space: true,
            restore_clipboard: true,
            check_focus: true,
        }
    }
}

impl Default for SoundsConfig {
    fn default() -> Self {
        Self { enabled: true }
    }
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            port: 7777,
            indicator: true,
        }
    }
}

impl WhisperConfig {
    pub fn use_gpu(&self) -> bool {
        self.device != "cpu"
    }

    /// GGML file name for this model + compute type, e.g. `ggml-large-v3-turbo-q8_0.bin`.
    pub fn model_file(&self) -> Result<String> {
        const MODELS: &[&str] = &[
            "tiny",
            "tiny.en",
            "base",
            "base.en",
            "small",
            "small.en",
            "medium",
            "medium.en",
            "large-v1",
            "large-v2",
            "large-v3",
            "large-v3-turbo",
        ];
        if !MODELS.contains(&self.model.as_str()) {
            bail!(
                "unknown whisper model {:?}; choose one of: {}",
                self.model,
                MODELS.join(", ")
            );
        }
        // compute_type keeps the Python version's values working.
        let suffix = match self.compute_type.as_str() {
            "float16" | "f16" | "float32" | "bfloat16" => "",
            "int8" | "int8_float16" | "int8_float32" | "int8_bfloat16" | "q8_0" => "-q8_0",
            "q5_0" | "q5_1" => "-q5_0",
            other => bail!("unknown compute_type {other:?}; use float16, int8 or q5_0"),
        };
        Ok(format!("ggml-{}{suffix}.bin", self.model))
    }
}

pub struct Paths {
    pub config_file: PathBuf,
    pub data_dir: PathBuf,
}

impl Paths {
    pub fn detect() -> Result<Self> {
        let dirs = directories::ProjectDirs::from("", "", "hey-listen")
            .context("could not determine home directory")?;
        Ok(Self {
            config_file: dirs.config_dir().join("config.toml"),
            data_dir: dirs.data_dir().to_path_buf(),
        })
    }

    pub fn models_dir(&self) -> PathBuf {
        self.data_dir.join("models")
    }

    pub fn history_file(&self) -> PathBuf {
        self.data_dir.join("history.jsonl")
    }
}

pub fn load(path: &Path) -> Result<Config> {
    if !path.exists() {
        std::fs::create_dir_all(path.parent().unwrap())?;
        std::fs::write(path, default_config())?;
    }
    let text = std::fs::read_to_string(path)?;
    let mut cfg: Config =
        toml_edit::de::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    // A config from before the built-in model, with cleanup on, was using Ollama:
    // keep it that way, and do not download a model nobody asked for.
    let names_backend = text
        .parse::<DocumentMut>()
        .ok()
        .and_then(|doc| doc.get("cleanup")?.get("backend").map(|_| ()))
        .is_some();
    if cfg.cleanup.enabled && !names_backend {
        cfg.cleanup.backend = CleanupBackend::Ollama;
    }
    Ok(cfg)
}

/// Write `cfg` back to the file, keeping the user's comments and layout.
pub fn save(cfg: &Config, path: &Path) -> Result<()> {
    let text = if path.exists() {
        std::fs::read_to_string(path)?
    } else {
        default_config()
    };
    let mut doc: DocumentMut = text
        .parse()
        .with_context(|| format!("parsing {}", path.display()))?;
    let fresh: DocumentMut = toml_edit::ser::to_string(cfg)?.parse()?;
    merge(doc.as_table_mut(), fresh.as_table());
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, doc.to_string())?;
    std::fs::rename(tmp, path)?;
    Ok(())
}

/// Copy values from `src` into `dst`, changing only values that differ so comments
/// and formatting on untouched lines survive.
fn merge(dst: &mut Table, src: &Table) {
    for (key, item) in src.iter() {
        // The serializer writes nested structs as inline tables; treat them as sections.
        let section = match item {
            Item::Table(t) => Some(t.clone()),
            Item::Value(toml_edit::Value::InlineTable(t)) => Some(t.clone().into_table()),
            _ => None,
        };
        if let Some(sub) = section {
            if !matches!(dst.get(key), Some(Item::Table(_))) {
                dst.insert(key, Item::Table(Table::new()));
            }
            if let Some(Item::Table(d)) = dst.get_mut(key) {
                merge(d, &sub);
            }
            continue;
        }
        if let Item::Value(v) = item {
            match dst.get_mut(key).and_then(Item::as_value_mut) {
                // Replace only the value: comments above the key live on the key, and
                // the trailing "# comment" lives in the value's decor, which we copy.
                Some(existing) if existing.to_string().trim() != v.to_string().trim() => {
                    let decor = existing.decor().clone();
                    *existing = v.clone();
                    *existing.decor_mut() = decor;
                }
                Some(_) => {}
                None => {
                    dst.insert(key, value(v.clone()));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_parses_to_defaults() {
        let cfg: Config = toml_edit::de::from_str(&default_config()).unwrap();
        assert_eq!(cfg, Config::default());
    }

    #[test]
    fn unknown_keys_are_rejected() {
        assert!(toml_edit::de::from_str::<Config>("bogus = 1").is_err());
    }

    #[test]
    fn python_era_config_still_loads() {
        let cfg: Config = toml_edit::de::from_str(
            "hotkey = \"KEY_RIGHTCTRL\"\n[whisper]\ncompute_type = \"float16\"\n",
        )
        .unwrap();
        assert_eq!(cfg.whisper.model_file().unwrap(), "ggml-large-v3-turbo.bin");
        assert_eq!(cfg.ui, UiConfig::default());
    }

    #[test]
    fn model_file_mapping() {
        let mut w = WhisperConfig::default();
        assert_eq!(w.model_file().unwrap(), "ggml-large-v3-turbo-q8_0.bin");
        w.model = "small".into();
        w.compute_type = "q5_0".into();
        assert_eq!(w.model_file().unwrap(), "ggml-small-q5_0.bin");
        w.model = "nope".into();
        assert!(w.model_file().is_err());
    }

    #[test]
    fn old_config_with_cleanup_on_stays_on_ollama() {
        let dir = std::env::temp_dir().join(format!("hl-cfg-old-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "[cleanup]\nenabled = true\nmodel = \"qwen2.5:7b-instruct\"\n",
        )
        .unwrap();
        assert_eq!(load(&path).unwrap().cleanup.backend, CleanupBackend::Ollama);
        std::fs::write(&path, "[cleanup]\nenabled = false\n").unwrap();
        assert_eq!(
            load(&path).unwrap().cleanup.backend,
            CleanupBackend::Builtin
        );
        std::fs::write(&path, "[cleanup]\nenabled = true\nbackend = \"builtin\"\n").unwrap();
        assert_eq!(
            load(&path).unwrap().cleanup.backend,
            CleanupBackend::Builtin
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn save_preserves_comments() {
        let dir = std::env::temp_dir().join(format!("hl-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, default_config()).unwrap();
        let mut cfg = load(&path).unwrap();
        cfg.cleanup.enabled = true;
        cfg.whisper.vocabulary = vec!["Bazzite".into()];
        save(&cfg, &path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# LLM pass to strip filler words"), "{text}");
        assert!(text.contains("# tiny, base, small"), "{text}");
        assert!(text.contains("vocabulary = [\"Bazzite\"]"));
        assert_eq!(load(&path).unwrap(), cfg);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
