//! How a picked video goes out, decided in one place for the review that
//! shows it and the send that follows.
//!
//! Phones play only MP4 in the chat, and WhatsApp drops a video message in
//! another container (a QuickTime `.mov`, WebM, MKV, AVI) without telling
//! either side (#553). An MP4 goes as it is, at the resolution and quality it
//! was made with. H.264 in a QuickTime file is given an MP4's header, its
//! pictures and sound untouched. Anything else is converted by the
//! computer's `ffmpeg` where there is one, at up to 1080p, and goes as a
//! document where there is not, which arrives as the original file.

use std::io::{Cursor, Read, Seek};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::ColorImage;
use mp4::{Mp4Box, WriteBox};

use crate::contain::contained;

/// How a video reaches the chat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// The file's own bytes.
    Original,
    /// The same pictures and sound behind an MP4's header.
    Rewrapped,
    /// Encoded again, as H.264 and AAC in an MP4.
    Converted,
    /// The file's own bytes, as a document.
    Document,
}

/// What the review shows of a staged video.
#[derive(Clone, Debug)]
pub struct Preview {
    pub route: Route,
    /// An upright frame, about a second in.
    pub picture: Option<Arc<ColorImage>>,
    /// The size it plays at once sent, upright; zero when unknown.
    pub width: u32,
    pub height: u32,
    pub seconds: Option<u32>,
    pub size: u64,
}

impl Preview {
    /// Whether WhatsApp's apps would call it HD: 720 lines or more on the
    /// short side, where their standard quality stops at 480.
    pub fn is_hd(&self) -> bool {
        self.width.min(self.height) >= 720
    }
}

/// Longest side of the review's frame.
const PREVIEW_SIDE: u32 = 960;
/// Longest side of a converted video: 1080p, turned either way.
const CONVERTED_SIDE: u32 = 1920;
/// How long reading a frame or a size may take, before the review goes
/// without it.
const LOOK_TIME: Duration = Duration::from_secs(15);
/// How often a running `ffmpeg` is looked at, for its end or a cancel.
const POLL: Duration = Duration::from_millis(100);
/// The most read of what `ffmpeg` prints: one PNG frame, far below this.
const ANSWER_MAX: u64 = 32 * 1024 * 1024;

/// The reader `ffmpeg` is held to for a file, by its extension: left to
/// guess from the content, it would open a playlist that names other files.
fn demuxer(path: &Path) -> Option<&'static str> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match extension.as_str() {
        "mp4" | "m4v" | "mov" | "qt" | "3gp" | "3g2" => "mov",
        "mkv" | "webm" => "matroska",
        "avi" => "avi",
        "wmv" => "asf",
        "flv" => "flv",
        "mpg" | "mpeg" => "mpeg",
        "mts" | "m2ts" => "mpegts",
        _ => return None,
    })
}

/// Whether the file is a video this module knows how to send.
pub fn is_video_file(path: &Path) -> bool {
    demuxer(path).is_some()
}

/// What an MP4 or QuickTime file says about itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Facts {
    h264: bool,
    /// Whether phones play its pictures and sound as they are.
    everywhere: bool,
    width: u32,
    height: u32,
    seconds: u32,
}

/// The facts of the file of `size` bytes in `reader`, or `None` for one that
/// is not readable as an MP4.
fn facts<R: Read + Seek>(reader: R, size: u64) -> Option<Facts> {
    contained(|| {
        let source = crate::mp4_file::open(reader, size).ok()?;
        let track = crate::mp4_file::track(&source, mp4::TrackType::Video).ok()?;
        let (width, height) = crate::video::upright_size(track);
        Some(Facts {
            h264: track.media_type().ok() == Some(mp4::MediaType::H264),
            everywhere: plays_everywhere(&source, track),
            width,
            height,
            seconds: source.duration().as_secs_f64().round() as u32,
        })
    })
    .unwrap_or(None)
}

/// Whether a phone plays every track that matters: 8-bit H.264 pictures, and
/// AAC-LC if there is sound at all.
fn plays_everywhere<R: Read + Seek>(source: &mp4::Mp4Reader<R>, video: &mp4::Mp4Track) -> bool {
    // Baseline, Main and High; the profiles past them hold more than eight
    // bits or 4:2:0, which phones do not decode.
    let pictures = video
        .trak
        .mdia
        .minf
        .stbl
        .stsd
        .avc1
        .as_ref()
        .is_some_and(|avc1| matches!(avc1.avcc.avc_profile_indication, 66 | 77 | 100));
    let has_sound = source
        .moov
        .traks
        .iter()
        .any(|trak| kind(trak) == Some(mp4::TrackType::Audio));
    pictures
        && (!has_sound
            || crate::mp4_file::track(source, mp4::TrackType::Audio).is_ok_and(|sound| {
                sound.audio_profile().ok() == Some(mp4::AudioObjectType::AacLowComplexity)
            }))
}

/// A picture or sound track; `None` for the time codes, captions and
/// metadata a camera adds.
fn kind(trak: &mp4::TrakBox) -> Option<mp4::TrackType> {
    mp4::TrackType::try_from(&trak.mdia.hdlr.handler_type)
        .ok()
        .filter(|kind| matches!(kind, mp4::TrackType::Video | mp4::TrackType::Audio))
}

/// How the file at `path` goes, given its `facts` and whether `ffmpeg` is
/// there to `convert` it.
fn route(path: &Path, facts: Option<&Facts>, convert: bool) -> Route {
    let mp4 = mime_guess2::from_path(path).first_raw() == Some("video/mp4");
    match facts {
        Some(facts) if mp4 && facts.h264 => Route::Original,
        Some(facts) if !mp4 && facts.everywhere => Route::Rewrapped,
        // An MP4 not understood here may still be one phones play.
        None if mp4 => Route::Original,
        _ if convert => Route::Converted,
        _ if mp4 => Route::Original,
        _ => Route::Document,
    }
}

/// The file at `path`, and its size.
fn opened(path: &Path) -> Option<(std::io::BufReader<std::fs::File>, u64)> {
    let file = std::fs::File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    Some((std::io::BufReader::new(file), size))
}

/// The size [`converted`] gives a video of `width` by `height`.
fn converted_size(width: u32, height: u32) -> (u32, u32) {
    let longest = u64::from(width.max(height));
    let fit = |side: u32| {
        let side = u64::from(side);
        let side = if longest > u64::from(CONVERTED_SIDE) {
            side * u64::from(CONVERTED_SIDE) / longest
        } else {
            side
        };
        side as u32 & !1
    };
    (fit(width), fit(height))
}

/// Reads what the review shows of the video at `path`. Takes a moment: never
/// on the interface thread.
pub(crate) fn preview(path: &Path) -> Option<Preview> {
    let demuxer = demuxer(path)?;
    // Many videos picked at once are looked at one by one.
    static LOOKING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _turn = LOOKING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (file, size) = opened(path)?;
    let facts = facts(file, size);
    let convert = crate::animation::ffmpeg_present();
    let route = route(path, facts.as_ref(), convert);
    let mut picture = facts
        .filter(|facts| facts.h264)
        .and_then(|_| crate::video::still(|| opened(path), Duration::from_secs(1), PREVIEW_SIDE));
    if picture.is_none() && convert {
        picture = still(path, demuxer);
    }
    let (width, height, seconds) = match facts {
        Some(facts) => (facts.width, facts.height, Some(facts.seconds)),
        None if convert => probe(path, demuxer).unwrap_or_default(),
        None => (0, 0, None),
    };
    let (width, height) = if route == Route::Converted {
        converted_size(width, height)
    } else {
        (width, height)
    };
    Some(Preview {
        route,
        picture: picture.map(Arc::new),
        width,
        height,
        seconds: seconds.filter(|seconds| *seconds > 0),
        size,
    })
}

/// The MP4 to send in place of `bytes`, the file at `path`, or `None` for one
/// that goes as it is: by itself, or as a document when nothing here could
/// turn it into an MP4. Stops early once `cancelled`.
pub(crate) fn for_sending(
    path: &Path,
    bytes: &[u8],
    cancelled: &dyn Fn() -> bool,
) -> Option<Vec<u8>> {
    let demuxer = demuxer(path)?;
    let facts = facts(Cursor::new(bytes), bytes.len() as u64);
    let convert = crate::animation::ffmpeg_present();
    match route(path, facts.as_ref(), convert) {
        Route::Original | Route::Document => None,
        Route::Rewrapped => rewrapped(bytes).or_else(|| {
            convert
                .then(|| converted(path, demuxer, cancelled))
                .flatten()
        }),
        Route::Converted => converted(path, demuxer, cancelled),
    }
}

/// `bytes`, a QuickTime file of H.264 and AAC, as an MP4 with the same
/// pictures and sound.
///
/// The media stays where it is. The boxes describing it are written anew:
/// `mp4` reads QuickTime's and writes MP4's, without what only QuickTime
/// knows (its sound description, time codes, camera metadata), and every
/// chunk offset moves by what now stands in front.
fn rewrapped(bytes: &[u8]) -> Option<Vec<u8>> {
    contained(|| {
        let source = crate::mp4_file::open(Cursor::new(bytes), bytes.len() as u64).ok()?;
        // A fragmented file describes its samples beside them instead.
        if !source.moofs.is_empty() {
            return None;
        }
        let mut moov = source.moov.clone();
        moov.meta = None;
        moov.udta = None;
        moov.mvex = None;
        let mut taken = Vec::new();
        moov.traks.retain(|trak| {
            let Some(kind) = kind(trak).filter(|kind| !taken.contains(kind)) else {
                return false;
            };
            taken.push(kind);
            true
        });
        let ftyp = mp4::FtypBox {
            major_brand: (*b"isom").into(),
            minor_version: 512,
            compatible_brands: [*b"isom", *b"iso2", *b"avc1", *b"mp41"]
                .map(Into::into)
                .to_vec(),
        };
        // An offset takes the same room whatever it says, so the length of
        // the new header is known before the offsets are.
        let shift = ftyp.box_size() + moov.box_size();
        for trak in &mut moov.traks {
            let stbl = &mut trak.mdia.minf.stbl;
            for offset in stbl.stco.iter_mut().flat_map(|stco| &mut stco.entries) {
                *offset = u32::try_from(u64::from(*offset) + shift).ok()?;
            }
            for offset in stbl.co64.iter_mut().flat_map(|co64| &mut co64.entries) {
                *offset = offset.checked_add(shift)?;
            }
        }
        let mut out = Vec::with_capacity(bytes.len() + usize::try_from(shift).ok()?);
        ftyp.write_box(&mut out).ok()?;
        moov.write_box(&mut out).ok()?;
        if out.len() as u64 != shift {
            return None;
        }
        out.extend_from_slice(bytes);
        // The old header becomes blank space: read again it would be a
        // second one, and it holds where the video was taken.
        let old = &mut out[usize::try_from(shift).ok()?..];
        for (start, end, name) in top_level(bytes) {
            if name != *b"mdat" {
                old[start + 4..start + 8].copy_from_slice(b"free");
                old[start + 8..end].fill(0);
            }
        }
        Some(out)
    })
    .unwrap_or(None)
}

/// The top-level boxes: where each starts and ends, and its name. One with a
/// 64-bit size keeps to the media, the only kind that long.
fn top_level(bytes: &[u8]) -> Vec<(usize, usize, [u8; 4])> {
    let mut boxes = Vec::new();
    let mut start = 0;
    while let Some(header) = bytes.get(start..start + 8) {
        let short = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
        let name = [header[4], header[5], header[6], header[7]];
        let size = match short {
            0 => Some(bytes.len() - start),
            1 => bytes
                .get(start + 8..start + 16)
                .and_then(|long| long.try_into().ok())
                .and_then(|long| usize::try_from(u64::from_be_bytes(long)).ok()),
            short => usize::try_from(short).ok(),
        };
        let Some(end) = size
            .filter(|size| *size >= 8)
            .and_then(|size| start.checked_add(size))
            .filter(|end| *end <= bytes.len())
        else {
            break;
        };
        // Blanking a long box from its eighth byte on would take its size.
        if short != 1 || name == *b"mdat" {
            boxes.push((start, end, name));
        }
        start = end;
    }
    boxes
}

/// `path` as `ffmpeg` takes a file, whatever characters its name holds.
fn file_argument(path: &Path) -> std::ffi::OsString {
    let mut argument = std::ffi::OsString::from("file:");
    argument.push(path);
    argument
}

/// `ffmpeg` or `ffprobe` about to read `path`, and nothing else.
fn reading(tool: &str, path: &Path, demuxer: &str, before: &[&str]) -> Command {
    let mut command = crate::animation::tool(tool);
    command
        .args(["-v", "error"])
        .args(before)
        .args(["-protocol_whitelist", "file,pipe", "-f", demuxer, "-i"])
        .arg(file_argument(path));
    command
}

/// Runs `command` to its end and returns what it printed, or `None` when it
/// fails, takes longer than `limit`, or is `cancelled`.
fn run(
    mut command: Command,
    limit: Option<Duration>,
    cancelled: &dyn Fn() -> bool,
) -> Option<Vec<u8>> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut printed = Vec::new();
        let _ = stdout.take(ANSWER_MAX).read_to_end(&mut printed);
        printed
    });
    let started = Instant::now();
    let succeeded = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if !cancelled() && limit.is_none_or(|limit| started.elapsed() < limit) => {
                std::thread::sleep(POLL);
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    let printed = reader.join().ok()?;
    succeeded.then_some(printed)
}

/// A frame of a video MultiZap does not decode itself, about a second in, or
/// its first when it is shorter.
fn still(path: &Path, demuxer: &str) -> Option<ColorImage> {
    ["1", "0"].into_iter().find_map(|at| {
        let mut command = reading("ffmpeg", path, demuxer, &["-ss", at]);
        command.args(["-frames:v", "1", "-vf"]);
        command.arg(fitted(PREVIEW_SIDE));
        command.args(["-f", "image2pipe", "-c:v", "png", "pipe:1"]);
        let printed = run(command, Some(LOOK_TIME), &|| false)?;
        let picture = image::load_from_memory(&printed).ok()?.into_rgba8();
        Some(ColorImage::from_rgba_unmultiplied(
            [picture.width() as usize, picture.height() as usize],
            &picture,
        ))
    })
}

/// The filter that fits a video within `side` on its longest side, never
/// larger than it is, with the even sides H.264 needs.
fn fitted(side: u32) -> String {
    format!(
        "scale=w='min({side},iw)':h='min({side},ih)':\
         force_original_aspect_ratio=decrease:force_divisible_by=2"
    )
}

/// Width, height and length of a video MultiZap does not read itself.
fn probe(path: &Path, demuxer: &str) -> Option<(u32, u32, Option<u32>)> {
    let mut command = reading("ffprobe", path, demuxer, &[]);
    command.args([
        "-select_streams",
        "v:0",
        "-show_entries",
        "stream=width,height:format=duration",
        "-of",
        "json",
    ]);
    probed(&run(command, Some(LOOK_TIME), &|| false)?)
}

/// Reads `ffprobe`'s JSON.
fn probed(printed: &[u8]) -> Option<(u32, u32, Option<u32>)> {
    let answer: serde_json::Value = serde_json::from_slice(printed).ok()?;
    let stream = answer.get("streams")?.get(0)?;
    let side = |name: &str| {
        stream
            .get(name)
            .and_then(serde_json::Value::as_u64)
            .and_then(|side| u32::try_from(side).ok())
    };
    let seconds = answer
        .get("format")
        .and_then(|format| format.get("duration"))
        .and_then(serde_json::Value::as_str)
        .and_then(|seconds| seconds.parse::<f64>().ok())
        .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
        .map(|seconds| seconds.round() as u32);
    Some((side("width")?, side("height")?, seconds))
}

/// One conversion at a time: each already takes every core.
static CONVERTING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The video at `path` as an MP4 phones play, encoded by `ffmpeg` at a
/// quality near the original's.
fn converted(path: &Path, demuxer: &str, cancelled: &dyn Fn() -> bool) -> Option<Vec<u8>> {
    use std::sync::TryLockError;

    let _turn = loop {
        match CONVERTING.try_lock() {
            Ok(turn) => break turn,
            Err(TryLockError::Poisoned(turn)) => break turn.into_inner(),
            Err(TryLockError::WouldBlock) if cancelled() => return None,
            Err(TryLockError::WouldBlock) => std::thread::sleep(POLL),
        }
    };
    let folder = tempfile::tempdir().ok()?;
    let output = folder.path().join("video.mp4");
    // Some systems ship an `ffmpeg` without x264, but with Cisco's encoder.
    let encoders: [&[&str]; 2] = [
        &["libx264", "-preset", "veryfast", "-crf", "20"],
        &["libopenh264", "-b:v", "6M"],
    ];
    let made = encoders.into_iter().any(|encoder| {
        let mut command = reading("ffmpeg", path, demuxer, &["-nostdin", "-y"]);
        command.args(["-map", "0:v:0", "-map", "0:a:0?", "-sn", "-dn"]);
        // Where and with what it was filmed stays here.
        command.args(["-map_metadata", "-1", "-map_chapters", "-1", "-vf"]);
        command.arg(fitted(CONVERTED_SIDE));
        command.arg("-c:v").args(encoder);
        command.args(["-pix_fmt", "yuv420p"]);
        command.args(["-c:a", "aac", "-b:a", "160k", "-ac", "2"]);
        command.args(["-movflags", "+faststart", "-f", "mp4"]);
        command.arg(file_argument(&output));
        !cancelled() && run(command, None, cancelled).is_some()
    });
    let bytes = made.then(|| std::fs::read(&output).ok()).flatten()?;
    // Sent only if it is what was asked for.
    facts(Cursor::new(&bytes), bytes.len() as u64)
        .is_some_and(|facts| facts.everywhere)
        .then_some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/video/sample.mp4"
    );

    fn sample() -> Vec<u8> {
        std::fs::read(SAMPLE).unwrap()
    }

    fn read(bytes: &[u8]) -> Option<Facts> {
        facts(Cursor::new(bytes), bytes.len() as u64)
    }

    /// Every sample of the picture and sound tracks, with its time.
    fn samples(bytes: &[u8]) -> Vec<(u64, i32, Vec<u8>)> {
        let mut source =
            crate::mp4_file::open(Cursor::new(bytes), bytes.len() as u64).expect("readable");
        let mut tracks: Vec<_> = source
            .tracks()
            .iter()
            .map(|(id, track)| (*id, track.sample_count()))
            .collect();
        tracks.sort_unstable();
        let mut found = Vec::new();
        for (id, count) in tracks {
            for sample in 1..=count {
                let sample = source.read_sample(id, sample).unwrap().unwrap();
                found.push((
                    sample.start_time,
                    sample.rendering_offset,
                    sample.bytes.to_vec(),
                ));
            }
        }
        found
    }

    #[test]
    fn a_rewrapped_video_holds_the_same_pictures_and_sound() {
        let before = sample();
        let after = rewrapped(&before).expect("H.264 and AAC");
        assert_eq!(&after[4..12], b"ftypisom");
        let names: Vec<_> = top_level(&after)
            .into_iter()
            .map(|(_, _, name)| name)
            .collect();
        for name in [*b"ftyp", *b"moov", *b"mdat"] {
            assert_eq!(names.iter().filter(|other| **other == name).count(), 1);
        }
        assert_eq!(read(&after), read(&before));
        let (before, after) = (samples(&before), samples(&after));
        assert!(!before.is_empty());
        assert!(before == after, "a sample moved or changed");
    }

    #[test]
    fn the_route_keeps_quality_first_and_a_document_last() {
        let playable = read(&sample()).expect("the fixture reads");
        assert!(playable.h264 && playable.everywhere);
        let hevc = Facts {
            h264: false,
            everywhere: false,
            ..playable
        };
        let route = |name: &str, facts: Option<Facts>, convert: bool| {
            super::route(Path::new(name), facts.as_ref(), convert)
        };
        for convert in [false, true] {
            assert_eq!(route("a.mp4", Some(playable), convert), Route::Original);
            assert_eq!(route("a.MOV", Some(playable), convert), Route::Rewrapped);
            assert_eq!(route("a.m4v", Some(playable), convert), Route::Rewrapped);
            // An MP4 not understood here goes as it always did.
            assert_eq!(route("a.mp4", None, convert), Route::Original);
        }
        assert_eq!(route("a.mov", Some(hevc), true), Route::Converted);
        assert_eq!(route("a.mov", Some(hevc), false), Route::Document);
        assert_eq!(route("a.mp4", Some(hevc), true), Route::Converted);
        assert_eq!(route("a.mp4", Some(hevc), false), Route::Original);
        assert_eq!(route("a.webm", None, true), Route::Converted);
        assert_eq!(route("a.webm", None, false), Route::Document);
    }

    /// A phone films lying down and says how to turn it: the size shown and
    /// sent is the turned one.
    #[test]
    fn a_video_filmed_upright_is_measured_upright() {
        let mut bytes = sample();
        let lying = read(&bytes).unwrap();
        assert!(lying.width > lying.height);
        crate::video::tests::turn_track(&mut bytes);
        let upright = read(&bytes).unwrap();
        assert_eq!((upright.width, upright.height), (lying.height, lying.width));
    }

    #[test]
    fn a_converted_video_keeps_its_shape_within_1080p() {
        assert_eq!(converted_size(3840, 2160), (1920, 1080));
        assert_eq!(converted_size(2160, 3840), (1080, 1920));
        assert_eq!(converted_size(1281, 721), (1280, 720));
        assert_eq!(converted_size(0, 0), (0, 0));
    }

    #[test]
    fn hd_is_told_by_the_short_side() {
        let sized = |width, height| Preview {
            route: Route::Original,
            picture: None,
            width,
            height,
            seconds: None,
            size: 0,
        };
        assert!(sized(1280, 720).is_hd());
        assert!(sized(720, 1280).is_hd());
        assert!(!sized(854, 480).is_hd());
        assert!(!sized(0, 0).is_hd());
    }

    #[test]
    fn only_videos_with_a_known_reader_are_looked_at() {
        for name in ["a.mp4", "a.MOV", "b.webm", "c.mkv", "d.avi"] {
            assert!(is_video_file(Path::new(name)), "{name}");
        }
        // TypeScript shares its extension with broadcast video.
        for name in ["main.ts", "list.m3u8", "a.gif", "mp4", "a.pdf"] {
            assert!(!is_video_file(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn a_probe_answer_gives_the_size_and_length() {
        let answer = br#"{"streams":[{"width":1280,"height":720}],"format":{"duration":"12.6"}}"#;
        assert_eq!(probed(answer), Some((1280, 720, Some(13))));
        let untimed = br#"{"streams":[{"width":1280,"height":720}],"format":{}}"#;
        assert_eq!(probed(untimed), Some((1280, 720, None)));
        assert_eq!(probed(br#"{"streams":[]}"#), None);
        assert_eq!(probed(b"not JSON"), None);
    }

    /// Converts for real where `ffmpeg` is there to do it: a WebM made from
    /// the fixture becomes an MP4 of the same size, a cancel stops it, and a
    /// file that is no video goes as it is.
    #[test]
    fn a_webm_is_converted_where_ffmpeg_can() {
        if !crate::animation::ffmpeg_present() {
            return;
        }
        let folder = tempfile::tempdir().unwrap();
        let webm = folder.path().join("clip.webm");
        let made = crate::animation::tool("ffmpeg")
            .args(["-v", "error", "-nostdin", "-i", SAMPLE])
            .args(["-t", "1", "-c:v", "libvpx", "-deadline", "realtime"])
            .args(["-cpu-used", "8", "-an"])
            .arg(&webm)
            .status()
            .is_ok_and(|status| status.success());
        if !made {
            return;
        }
        let shown = preview(&webm).expect("a video");
        assert_eq!(shown.route, Route::Converted);
        assert!(shown.picture.is_some());
        let bytes = std::fs::read(&webm).unwrap();
        let sent = for_sending(&webm, &bytes, &|| false).expect("converted");
        let facts = read(&sent).unwrap();
        assert!(facts.everywhere);
        assert_eq!((facts.width, facts.height), (shown.width, shown.height));
        assert_eq!(for_sending(&webm, &bytes, &|| true), None);

        let broken = folder.path().join("broken.webm");
        std::fs::write(&broken, b"no video at all").unwrap();
        assert_eq!(for_sending(&broken, b"no video at all", &|| false), None);
    }
}
