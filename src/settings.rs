//! User settings, kept in `~/.config/capture-screen/settings.ini`.

use gtk4::glib::{self, KeyFile, KeyFileFlags};
use std::path::{Path, PathBuf};

const GROUP: &str = "settings";

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// Where new screenshots are saved.
    pub folder: PathBuf,
    /// Keep the file through which GNOME hands over every screenshot.
    pub keep_original: bool,
    /// Capture an area as soon as the mouse is released, without adjusting it.
    pub quick_area: bool,
    /// Put every new screenshot on the clipboard.
    pub auto_copy: bool,
}

impl Default for Settings {
    fn default() -> Self {
        let pictures = glib::user_special_dir(glib::UserDirectory::Pictures);
        Self {
            folder: pictures
                .unwrap_or_else(glib::home_dir)
                .join("Capture Screen"),
            keep_original: false,
            quick_area: false,
            auto_copy: true,
        }
    }
}

impl Settings {
    pub fn path() -> PathBuf {
        glib::user_config_dir()
            .join("capture-screen")
            .join("settings.ini")
    }

    /// Missing or broken entries fall back to the defaults.
    pub fn load(path: &Path) -> Self {
        let mut settings = Self::default();
        let file = KeyFile::new();
        if file.load_from_file(path, KeyFileFlags::NONE).is_ok() {
            if let Ok(folder) = file.string(GROUP, "folder")
                && Path::new(&folder).is_absolute()
            {
                settings.folder = PathBuf::from(folder.as_str());
            }
            if let Ok(keep) = file.boolean(GROUP, "keep-original") {
                settings.keep_original = keep;
            }
            if let Ok(quick) = file.boolean(GROUP, "quick-area") {
                settings.quick_area = quick;
            }
            if let Ok(copy) = file.boolean(GROUP, "auto-copy") {
                settings.auto_copy = copy;
            }
        }
        settings
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let folder = self.folder.to_str().ok_or("Unsupported folder name")?;
        let file = KeyFile::new();
        file.set_string(GROUP, "folder", folder);
        file.set_boolean(GROUP, "keep-original", self.keep_original);
        file.set_boolean(GROUP, "quick-area", self.quick_area);
        file.set_boolean(GROUP, "auto-copy", self.auto_copy);
        file.save_to_file(path).map_err(|e| e.message().to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_a_round_trip_and_bad_files() {
        let dir = std::env::temp_dir().join(format!("capture-settings-{}", std::process::id()));
        let path = dir.join("a").join("settings.ini");
        assert_eq!(Settings::load(&path), Settings::default());
        let custom = Settings {
            folder: "/tmp/Ảnh của tôi".into(),
            keep_original: true,
            quick_area: true,
            auto_copy: false,
        };
        custom.save(&path).unwrap();
        assert_eq!(Settings::load(&path), custom);
        std::fs::write(&path, "[settings]\nfolder=relative\nkeep-original=maybe\n").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
