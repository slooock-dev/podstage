//! The session's preview: the stream library's small copies of the streamed
//! picture, written to the file the monitor reads ([`THUMB`]), each
//! interval, also while the screen stands still or the client is away.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ExtendedColorType, ImageEncoder};
use moonshine::session::stream::video::{Thumbnail, Thumbnails};
use podstage_core::fsx::beneath;
use podstage_core::monitor::THUMB;
use podstage_proto::session_files::SessionFile;
use tokio::sync::mpsc;

/// The preview's width in pixels; the height follows the picture.
const WIDTH: u32 = 640;

/// What the library makes for the preview of `file`, and where it arrives;
/// None with the preview off: nothing is made or written then. One picture
/// waits at most, so a slow disk skips pictures and holds no stream.
pub(super) fn pictures(file: &SessionFile) -> Option<(Thumbnails, mpsc::Receiver<Thumbnail>)> {
    let every = file.preview_interval_s.filter(|s| *s > 0)?;
    let (to, pictures) = mpsc::channel(1);
    let thumbnails = Thumbnails {
        every: Duration::from_secs(every),
        width: WIDTH,
        to,
    };
    Some((thumbnails, pictures))
}

/// Writes each of `pictures` below `home`, the sandbox HOME, until the
/// library is gone. A failure is logged once until a write works again.
pub(super) async fn keep(mut pictures: mpsc::Receiver<Thumbnail>, home: PathBuf) {
    let mut failing = false;
    while let Some(picture) = pictures.recv().await {
        let home = home.clone();
        let written = tokio::task::spawn_blocking(move || write(&home, &picture))
            .await
            .unwrap_or_else(|e| Err(io::Error::other(e)));
        match &written {
            Err(e) if !failing => tracing::warn!("the preview is not written: {e}"),
            _ => {}
        }
        failing = written.is_err();
    }
}

/// The picture as PNG at [`THUMB`] below `home`, whole or not at all. The
/// session writes that folder too: no link in it is followed.
fn write(home: &Path, picture: &Thumbnail) -> io::Result<()> {
    let rgb: Vec<u8> = picture
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|[r, g, b, _]| [*r, *g, *b])
        .collect();
    let mut png = Vec::new();
    PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::Adaptive)
        .write_image(&rgb, picture.width, picture.height, ExtendedColorType::Rgb8)
        .map_err(io::Error::other)?;
    beneath::write(home, Path::new(THUMB), 0o644, &png)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use super::*;

    fn picture(color: [u8; 4]) -> Thumbnail {
        Thumbnail {
            width: 4,
            height: 2,
            rgba: color.repeat(8),
        }
    }

    fn file(interval: serde_json::Value) -> SessionFile {
        let mut file = serde_json::json!({
            "session": "stream-b",
            "started": 1_700_000_000u64,
            "ports": { "rtsp": 48126, "video": 48114, "control": 48115, "audio": 48116 },
            "hdr": false,
            "surface": "bigpicture",
            "app": { "title": "Steam Big Picture", "command": ["steam"], "steam_integration": true },
            "share_dir": "/run/podstage",
        });
        if !interval.is_null() {
            file["preview_interval_s"] = interval;
        }
        serde_json::from_value(file).expect("session file")
    }

    #[test]
    fn nothing_is_made_with_the_preview_off() {
        podstage_testkit::covers!("F-MON-05");
        assert!(pictures(&file(serde_json::Value::Null)).is_none());
        assert!(pictures(&file(0.into())).is_none());
        let (thumbnails, _pictures) = pictures(&file(10.into())).expect("on");
        assert_eq!(thumbnails.every, Duration::from_secs(10));
        assert_eq!(thumbnails.width, 640);
        assert_eq!(thumbnails.to.max_capacity(), 1);
    }

    #[tokio::test]
    async fn each_picture_becomes_the_monitor_s_file() {
        podstage_testkit::covers!("F-MON-05");
        let home = tempfile::tempdir().unwrap();
        let (to, pictures) = mpsc::channel(1);
        let writer = tokio::spawn(keep(pictures, home.path().to_owned()));
        to.send(picture([200, 100, 50, 255])).await.unwrap();
        to.send(picture([10, 20, 30, 255])).await.unwrap();
        drop(to);
        writer.await.unwrap();

        let shown = image::open(home.path().join(THUMB)).unwrap().to_rgb8();
        assert_eq!(shown.dimensions(), (4, 2));
        assert!(shown.pixels().all(|p| p.0 == [10, 20, 30]), "the last one");
        let folder = home.path().join(".cache/podstage");
        assert_eq!(fs::read_dir(folder).unwrap().count(), 1, "no temp file");
    }

    /// A game may put a link in its HOME, at the file or on its way: the
    /// streamer runs outside the app's sandbox and writes nothing there.
    #[test]
    fn a_planted_link_is_not_written_through() {
        podstage_testkit::covers!("F-MON-05");
        let t = tempfile::tempdir().unwrap();
        let (home, other) = (t.path().join("home"), t.path().join("other"));
        fs::create_dir_all(home.join(".cache/podstage")).unwrap();
        fs::create_dir(&other).unwrap();
        fs::write(other.join("file"), "kept").unwrap();
        symlink(other.join("file"), home.join(THUMB)).unwrap();
        write(&home, &picture([1, 2, 3, 255])).unwrap();
        assert_eq!(fs::read(other.join("file")).unwrap(), b"kept");
        assert!(home.join(THUMB).symlink_metadata().unwrap().is_file());

        fs::remove_dir_all(home.join(".cache")).unwrap();
        symlink(&other, home.join(".cache")).unwrap();
        assert!(write(&home, &picture([1, 2, 3, 255])).is_err());
        assert_eq!(fs::read_dir(&other).unwrap().count(), 1);
    }
}
