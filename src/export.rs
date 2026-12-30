//! Turning the rendered surface into files and clipboard content.

use gtk4::cairo::ImageSurface;
use gtk4::gdk_pixbuf::{Colorspace, Pixbuf};
use gtk4::glib;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageFormat {
    Png,
    Jpeg,
}

/// Choose the format from the file name. A name without extension becomes PNG.
pub fn target(path: &Path) -> Result<(PathBuf, ImageFormat), String> {
    let Some(ext) = path.extension() else {
        let path = path.with_extension("png");
        // The file dialog only asked about the name without ".png".
        if path.exists() {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            return Err(format!("{name} already exists"));
        }
        return Ok((path, ImageFormat::Png));
    };
    match ext.to_string_lossy().to_lowercase().as_str() {
        "png" => Ok((path.to_owned(), ImageFormat::Png)),
        "jpg" | "jpeg" => Ok((path.to_owned(), ImageFormat::Jpeg)),
        other => Err(format!(".{other} is not supported, use .png or .jpg")),
    }
}

/// Cairo stores premultiplied native-endian ARGB, GdkPixbuf wants straight RGBA.
pub fn to_pixbuf(mut surface: ImageSurface) -> Result<Pixbuf, String> {
    let (w, h) = (surface.width(), surface.height());
    let stride = surface.stride() as usize;
    let data = surface.data().map_err(|e| e.to_string())?;
    let mut out = Vec::with_capacity(w as usize * h as usize * 4);
    for row in data.chunks_exact(stride) {
        for px in row[..w as usize * 4].as_chunks::<4>().0 {
            let [a, r, g, b] = u32::from_ne_bytes(*px).to_be_bytes();
            let straight = |c: u8| match a {
                0 => 0,
                255 => c,
                _ => ((c as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8,
            };
            out.extend([straight(r), straight(g), straight(b), a]);
        }
    }
    let bytes = glib::Bytes::from_owned(out);
    Ok(Pixbuf::from_bytes(
        &bytes,
        Colorspace::Rgb,
        true,
        8,
        w,
        h,
        w * 4,
    ))
}

/// Write next to the target and rename, so that a failed save (a full disk, for
/// example) never damages the file that is being replaced.
pub fn save(pixbuf: &Pixbuf, path: &Path, format: ImageFormat) -> Result<(), String> {
    let name = path
        .file_name()
        .ok_or("Missing file name")?
        .to_string_lossy();
    let part = path.with_file_name(format!(".{name}.{}.part", std::process::id()));
    let data = match format {
        ImageFormat::Png => pixbuf.save_to_bufferv("png", &[]),
        ImageFormat::Jpeg => pixbuf.save_to_bufferv("jpeg", &[("quality", "92")]),
    };
    let data = data.map_err(|e| e.message().to_owned())?;
    let result = std::fs::write(&part, data)
        .and_then(|()| std::fs::rename(&part, path))
        .map_err(|e| reason(&e));
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result
}

/// Why a file could not be written, in plain words.
fn reason(e: &io::Error) -> String {
    match e.kind() {
        ErrorKind::PermissionDenied => "no permission to write to this folder".into(),
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => "the disk is full".into(),
        ErrorKind::ReadOnlyFilesystem => "this disk is read-only".into(),
        ErrorKind::NotFound => "the folder does not exist".into(),
        _ => e.to_string(),
    }
}

/// File name for a new screenshot, without a folder.
pub fn default_name() -> String {
    glib::DateTime::now_local()
        .and_then(|t| t.format("Screenshot_%Y-%m-%d_%H-%M-%S.png"))
        .map_or_else(|_| "Screenshot.png".into(), Into::into)
}

/// An unused path in `folder`, which is created when missing.
pub fn new_file(folder: &Path, name: &str) -> Result<PathBuf, String> {
    std::fs::create_dir_all(folder).map_err(|e| reason(&e))?;
    let stem = name.trim_end_matches(".png");
    let numbered = (1..).map(|i| folder.join(format!("{stem}-{i}.png")));
    std::iter::once(folder.join(name))
        .chain(numbered)
        .find(|p| !p.exists())
        .ok_or_else(|| "No free file name left".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk4::cairo::{Context, Format};

    #[test]
    fn format_follows_the_extension() {
        assert_eq!(target(Path::new("/x/a.PNG")).unwrap().1, ImageFormat::Png);
        assert_eq!(target(Path::new("/x/a.jpg")).unwrap().1, ImageFormat::Jpeg);
        let (path, format) = target(Path::new("/x/a")).unwrap();
        assert_eq!(
            (path, format),
            (PathBuf::from("/x/a.png"), ImageFormat::Png)
        );
        assert!(target(Path::new("/x/a.webp")).is_err());
    }

    #[test]
    fn new_files_never_replace_old_ones_but_saving_does() {
        let dir = std::env::temp_dir().join(format!("capture-export-{}", std::process::id()));
        let folder = dir.join("new");
        let first = new_file(&folder, "s.png").unwrap();
        assert_eq!(first, folder.join("s.png"));
        std::fs::write(&first, "old").unwrap();
        assert_eq!(new_file(&folder, "s.png").unwrap(), folder.join("s-1.png"));

        let pixbuf = Pixbuf::new(Colorspace::Rgb, true, 8, 3, 2).unwrap();
        pixbuf.fill(0xff0000ff);
        save(&pixbuf, &first, ImageFormat::Png).unwrap();
        assert_eq!(Pixbuf::from_file(&first).unwrap().width(), 3);
        // No temporary file stays behind, not even after a failure.
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
        std::fs::create_dir(folder.join("taken.png")).unwrap();
        assert!(save(&pixbuf, &folder.join("taken.png"), ImageFormat::Png).is_err());
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 2);

        let gone = save(&pixbuf, &dir.join("gone/s.png"), ImageFormat::Png);
        assert_eq!(gone.unwrap_err(), "the folder does not exist");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn saved_files_load_back_with_the_same_colors() {
        let surface = ImageSurface::create(Format::ARgb32, 7, 5).unwrap();
        let cr = Context::new(&surface).unwrap();
        cr.set_source_rgb(1.0, 0.5, 0.0);
        cr.paint().unwrap();
        drop(cr);
        let pixbuf = to_pixbuf(surface).unwrap();
        let dir = std::env::temp_dir().join(format!("capture-screen-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, format) in [("t.png", ImageFormat::Png), ("t.jpg", ImageFormat::Jpeg)] {
            let path = dir.join(name);
            save(&pixbuf, &path, format).unwrap();
            let back = Pixbuf::from_file(&path).unwrap();
            assert_eq!((back.width(), back.height()), (7, 5));
            let px = back.read_pixel_bytes();
            for (got, want) in px[..3].iter().zip([255i32, 128, 0]) {
                assert!((*got as i32 - want).abs() <= 3, "{name}: {:?}", &px[..3]);
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
