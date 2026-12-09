//! The layouts file: JSON, written whole through a temporary file.

use std::path::{Path, PathBuf};

use deck_core::{DisplayId, DisplaySettings, Mode, Rotation};
use serde::{Deserialize, Serialize};

use crate::{check_name, Error, Layout, SavedDisplay};

/// Written into the file. A file with a higher version is refused rather
/// than overwritten.
pub const FORMAT_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct FileData {
    version: u32,
    layouts: Vec<LayoutData>,
}

#[derive(Serialize, Deserialize)]
struct LayoutData {
    name: String,
    displays: Vec<DisplayData>,
}

#[derive(Serialize, Deserialize)]
struct DisplayData {
    id: String,
    name: String,
    width: usize,
    height: usize,
    pixel_width: usize,
    pixel_height: usize,
    refresh_hz: f64,
    rotation: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    desktop_scale: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    color_profile: Option<String>,
}

impl From<&Layout> for LayoutData {
    fn from(layout: &Layout) -> Self {
        Self {
            name: layout.name.clone(),
            displays: layout
                .displays
                .iter()
                .map(|saved| {
                    let s = &saved.settings;
                    DisplayData {
                        id: s.id.as_str().to_string(),
                        name: saved.name.clone(),
                        width: s.mode.width,
                        height: s.mode.height,
                        pixel_width: s.mode.pixel_width,
                        pixel_height: s.mode.pixel_height,
                        refresh_hz: s.mode.refresh_hz,
                        rotation: s.rotation.degrees(),
                        desktop_scale: s.desktop_scale,
                        color_profile: s.color_profile.clone(),
                    }
                })
                .collect(),
        }
    }
}

impl TryFrom<LayoutData> for Layout {
    type Error = String;

    fn try_from(data: LayoutData) -> Result<Self, String> {
        let displays = data
            .displays
            .into_iter()
            .map(|d| {
                Ok(SavedDisplay {
                    settings: DisplaySettings {
                        id: DisplayId::parse(&d.id).ok_or(format!("bad display id {:?}", d.id))?,
                        mode: Mode {
                            width: d.width,
                            height: d.height,
                            pixel_width: d.pixel_width,
                            pixel_height: d.pixel_height,
                            refresh_hz: d.refresh_hz,
                        },
                        rotation: Rotation::from_degrees(f64::from(d.rotation))
                            .ok_or(format!("bad rotation {}", d.rotation))?,
                        desktop_scale: d.desktop_scale,
                        color_profile: d.color_profile,
                    },
                    name: d.name,
                })
            })
            .collect::<Result<_, String>>()
            .map_err(|e| format!("layout {:?}: {e}", data.name))?;
        Ok(Self {
            name: data.name,
            displays,
        })
    }
}

/// The layouts file. Every call reads the file again, so two programs
/// (the CLI and the window) see each other's changes.
#[derive(Debug, Clone)]
pub struct Store {
    path: PathBuf,
}

impl Store {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// `layouts.json` in this OS's settings folder (`DECK_CONFIG_DIR`
    /// overrides it). Fake displays from `--mock` get their own file, so
    /// they never mix with real ones.
    pub fn default_location(mock: bool) -> Result<Self, Error> {
        let dir = config_dir()
            .ok_or_else(|| Error("cannot find a settings folder; set DECK_CONFIG_DIR".into()))?;
        let file = if mock {
            "layouts-mock.json"
        } else {
            "layouts.json"
        };
        Ok(Self::new(dir.join(file)))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Every saved layout, in the order saved. No file means none.
    pub fn load(&self) -> Result<Vec<Layout>, Error> {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(self.error("cannot read", e)),
        };
        let data: FileData =
            serde_json::from_str(&text).map_err(|e| self.error("cannot understand", e))?;
        if data.version > FORMAT_VERSION {
            return Err(Error(format!(
                "{} was written by a newer version of deck (format {}); not touching it",
                self.path.display(),
                data.version
            )));
        }
        data.layouts
            .into_iter()
            .map(Layout::try_from)
            .collect::<Result<_, _>>()
            .map_err(|e| self.error("cannot understand", e))
    }

    /// The layout called `name`, ignoring case.
    pub fn get(&self, name: &str) -> Result<Layout, Error> {
        let name = check_name(name)?;
        let layouts = self.load()?;
        find(&layouts, name)
            .map(|i| layouts[i].clone())
            .ok_or_else(|| not_found(name, &layouts))
    }

    /// Saves `layout`, replacing one with the same name (ignoring case) in
    /// place. Returns true if it replaced one.
    pub fn put(&self, layout: Layout) -> Result<bool, Error> {
        check_name(&layout.name)?;
        let mut layouts = self.load()?;
        let replaced = match find(&layouts, &layout.name) {
            Some(index) => {
                layouts[index] = layout;
                true
            }
            None => {
                layouts.push(layout);
                false
            }
        };
        self.write(&layouts)?;
        Ok(replaced)
    }

    /// Deletes the layout called `name`, ignoring case, and returns it.
    pub fn remove(&self, name: &str) -> Result<Layout, Error> {
        let name = check_name(name)?;
        let mut layouts = self.load()?;
        let index = find(&layouts, name).ok_or_else(|| not_found(name, &layouts))?;
        let removed = layouts.remove(index);
        self.write(&layouts)?;
        Ok(removed)
    }

    fn write(&self, layouts: &[Layout]) -> Result<(), Error> {
        let data = FileData {
            version: FORMAT_VERSION,
            layouts: layouts.iter().map(LayoutData::from).collect(),
        };
        let mut text = serde_json::to_string_pretty(&data).map_err(|e| Error(e.to_string()))?;
        text.push('\n');
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| self.error("cannot create the folder of", e))?;
        }
        // Write beside the file, then swap it in, so a crash never leaves
        // half a file. Rename replaces the old file on every OS we support.
        let mut temporary = self.path.clone().into_os_string();
        temporary.push(".tmp");
        std::fs::write(&temporary, text).map_err(|e| self.error("cannot write", e))?;
        std::fs::rename(&temporary, &self.path).map_err(|e| self.error("cannot replace", e))
    }

    fn error(&self, what: &str, error: impl std::fmt::Display) -> Error {
        Error(format!("{what} {}: {error}", self.path.display()))
    }
}

fn find(layouts: &[Layout], name: &str) -> Option<usize> {
    layouts
        .iter()
        .position(|l| l.name.to_lowercase() == name.trim().to_lowercase())
}

fn not_found(name: &str, layouts: &[Layout]) -> Error {
    if layouts.is_empty() {
        return Error(format!("there is no layout {name:?}; none are saved"));
    }
    let names: Vec<_> = layouts.iter().map(|l| format!("{:?}", l.name)).collect();
    Error(format!(
        "there is no layout {name:?}; saved: {}",
        names.join(", ")
    ))
}

fn non_empty(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn config_dir() -> Option<PathBuf> {
    if let Some(dir) = non_empty("DECK_CONFIG_DIR") {
        return Some(dir);
    }
    if cfg!(windows) {
        non_empty("APPDATA").map(|d| d.join("deck"))
    } else if cfg!(target_os = "macos") {
        non_empty("HOME").map(|h| h.join("Library/Application Support/deck"))
    } else {
        non_empty("XDG_CONFIG_HOME")
            .filter(|d| d.is_absolute())
            .or_else(|| non_empty("HOME").map(|h| h.join(".config")))
            .map(|d| d.join("deck"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A store in a fresh folder under the system temp directory.
    fn store(test: &str) -> Store {
        let dir = std::env::temp_dir().join(format!("deck-layouts-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Store::new(dir.join("nested").join("layouts.json"))
    }

    fn layout(name: &str, hz: f64) -> Layout {
        Layout {
            name: name.into(),
            displays: vec![SavedDisplay {
                name: "ASUS PA279".into(),
                settings: DisplaySettings {
                    id: DisplayId::new("windows", r"\\?\DISPLAY#AUS27A1#5&1"),
                    mode: Mode {
                        width: 3840,
                        height: 2160,
                        pixel_width: 3840,
                        pixel_height: 2160,
                        refresh_hz: hz,
                    },
                    rotation: Rotation::Deg90,
                    desktop_scale: Some(1.5),
                    color_profile: Some("none".into()),
                },
            }],
        }
    }

    #[test]
    fn no_file_means_no_layouts() {
        let store = store("empty");
        assert!(store.load().unwrap().is_empty());
        assert!(store.get("Desk").unwrap_err().0.contains("none are saved"));
    }

    #[test]
    fn round_trip_keeps_every_setting() {
        let store = store("round-trip");
        let saved = layout("Desk", 59.94);
        assert!(!store.put(saved.clone()).unwrap());
        assert_eq!(store.load().unwrap(), vec![saved.clone()]);
        assert_eq!(store.get("desk").unwrap(), saved);
    }

    #[test]
    fn same_name_replaces_in_place() {
        let store = store("replace");
        store.put(layout("Desk", 60.0)).unwrap();
        store.put(layout("Sofa", 60.0)).unwrap();
        assert!(store.put(layout("DESK", 120.0)).unwrap());
        let names: Vec<_> = store.load().unwrap().into_iter().map(|l| l.name).collect();
        assert_eq!(names, ["DESK", "Sofa"]);
        assert_eq!(
            store.get("desk").unwrap().displays[0]
                .settings
                .mode
                .refresh_hz,
            120.0
        );
    }

    #[test]
    fn remove_deletes_and_lists_what_is_left() {
        let store = store("remove");
        store.put(layout("Desk", 60.0)).unwrap();
        store.put(layout("Sofa", 60.0)).unwrap();
        assert_eq!(store.remove("sofa").unwrap().name, "Sofa");
        let error = store.remove("Sofa").unwrap_err();
        assert!(error.0.contains("saved: \"Desk\""), "{error}");
    }

    #[test]
    fn a_damaged_file_is_reported_and_left_alone() {
        let store = store("damaged");
        std::fs::create_dir_all(store.path().parent().unwrap()).unwrap();
        std::fs::write(store.path(), "{ not json").unwrap();
        assert!(store.load().unwrap_err().0.contains("cannot understand"));
        assert!(store.put(layout("Desk", 60.0)).is_err());
        assert_eq!(std::fs::read_to_string(store.path()).unwrap(), "{ not json");
    }

    #[test]
    fn a_newer_format_is_refused() {
        let store = store("newer");
        std::fs::create_dir_all(store.path().parent().unwrap()).unwrap();
        std::fs::write(store.path(), r#"{"version": 99, "layouts": []}"#).unwrap();
        assert!(store.load().unwrap_err().0.contains("newer version"));
    }

    #[test]
    fn file_is_readable_json() {
        let store = store("format");
        store.put(layout("Desk", 59.94)).unwrap();
        let text = std::fs::read_to_string(store.path()).unwrap();
        assert!(text.contains("\"version\": 1"), "{text}");
        assert!(text.contains("\"refresh_hz\": 59.94"), "{text}");
        assert!(text.contains("\"rotation\": 90"), "{text}");
    }
}
