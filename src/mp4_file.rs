//! Opens MP4 files someone sent, refusing sample tables the `mp4` crate
//! trusts blindly.
//!
//! `mp4` reads every table a file claims, then panics or allocates by what
//! they say: a sample beyond the time table unwraps an error, a zero
//! `samples_per_chunk` divides by zero, and a constant sample size times a
//! huge count makes `read_sample` and our own timelines allocate gigabytes,
//! which aborts whatever the panic setting. `track` checks the one track a
//! caller reads before any sample is. Callers still run inside
//! [`crate::contain::contained`], for the panics no check here foresees.

use std::io::{Read, Seek};

/// The most samples a track may claim: 2^21, over 23 hours of video at 25
/// frames a second and 12 of AAC at 48 kHz. Timelines hold a few bytes per
/// sample, so a forged count cannot make them allocate more than a few
/// dozen megabytes.
pub(crate) const MAX_SAMPLES: u64 = 1 << 21;

/// Reads the header of the MP4 of `size` bytes in `reader`.
pub(crate) fn open<R: Read + Seek>(reader: R, size: u64) -> Result<mp4::Mp4Reader<R>, String> {
    mp4::Mp4Reader::read_header(reader, size)
        .map_err(|error| format!("not a readable MP4: {error}"))
}

/// The first track of `kind` in `mp4`, once its sample tables are known to
/// be safe to read.
pub(crate) fn track<R: Read + Seek>(
    mp4: &mp4::Mp4Reader<R>,
    kind: mp4::TrackType,
) -> Result<&mp4::Mp4Track, String> {
    let track = mp4
        .tracks()
        .values()
        .find(|track| track.track_type().ok() == Some(kind))
        .ok_or_else(|| format!("no {kind} track"))?;
    check(track, mp4.size())?;
    Ok(track)
}

/// Refuses a track whose samples `mp4` could not read without panicking or
/// allocating more than the file holds.
fn check(track: &mp4::Mp4Track, size: u64) -> Result<(), String> {
    let (count, bytes) = if track.trafs.is_empty() {
        let stbl = &track.trak.mdia.minf.stbl;
        let stsz = &stbl.stsz;
        let count = u64::from(stsz.sample_count);
        let bytes = if stsz.sample_size > 0 {
            u64::from(stsz.sample_size) * count
        } else {
            stsz.sample_sizes.iter().map(|&size| u64::from(size)).sum()
        };
        // `read_sample` unwraps the sample's time, which `sample_time` finds
        // only while the time table covers it, counting from 1 in a `u32`.
        let timed: u64 = stbl
            .stts
            .entries
            .iter()
            .map(|entry| u64::from(entry.sample_count))
            .sum();
        if timed < count || timed >= u64::from(u32::MAX) {
            return Err("its sample times do not match its samples".to_owned());
        }
        if stbl
            .stsc
            .entries
            .iter()
            .any(|entry| entry.samples_per_chunk == 0)
        {
            return Err("it has a chunk of no samples".to_owned());
        }
        (count, bytes)
    } else {
        let mut count = 0u64;
        let mut bytes = 0u64;
        for trun in track.trafs.iter().filter_map(|traf| traf.trun.as_ref()) {
            count += u64::from(trun.sample_count);
            bytes += trun
                .sample_sizes
                .iter()
                .map(|&size| u64::from(size))
                .sum::<u64>();
        }
        // `is_sync_sample` divides by the samples over the fragments, which
        // is zero when there are fewer samples than fragments.
        if count > 0 && count < track.trafs.len() as u64 {
            return Err("it has fewer samples than fragments".to_owned());
        }
        (count, bytes)
    };
    if count > MAX_SAMPLES {
        return Err(format!("it claims {count} samples"));
    }
    // Every sample lies in the file, so together they fit in it; one that
    // does not would have `read_sample` allocate its claimed size.
    if bytes > size {
        return Err("its samples add up to more than the file".to_owned());
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Cursor;

    /// A one-frame H.264 MP4 made by `mp4`'s own writer.
    pub(crate) fn one_frame() -> Vec<u8> {
        use mp4::{AvcConfig, FourCC, MediaConfig, Mp4Config, Mp4Sample, Mp4Writer, TrackConfig};
        let brand: FourCC = "isom".parse().unwrap();
        let config = Mp4Config {
            major_brand: brand,
            minor_version: 512,
            compatible_brands: vec![brand],
            timescale: 1000,
        };
        let mut writer = Mp4Writer::write_start(Cursor::new(Vec::new()), &config).unwrap();
        writer
            .add_track(&TrackConfig {
                track_type: mp4::TrackType::Video,
                timescale: 1000,
                language: "und".into(),
                media_conf: MediaConfig::AvcConfig(AvcConfig {
                    width: 16,
                    height: 16,
                    seq_param_set: vec![0x67, 0x42, 0x00, 0x0a, 0xf8, 0x41, 0xa2],
                    pic_param_set: vec![0x68, 0xce, 0x38, 0x80],
                }),
            })
            .unwrap();
        writer
            .write_sample(
                1,
                &Mp4Sample {
                    start_time: 0,
                    duration: 100,
                    rendering_offset: 0,
                    is_sync: true,
                    bytes: vec![0, 0, 0, 2, 0x65, 0x88].into(),
                },
            )
            .unwrap();
        writer.write_end().unwrap();
        writer.into_writer().into_inner()
    }

    /// `bytes` with the big-endian word `at` bytes after box `kind`'s name
    /// set to `value`.
    pub(crate) fn patched(mut bytes: Vec<u8>, kind: &[u8; 4], at: usize, value: u32) -> Vec<u8> {
        let name = bytes
            .windows(4)
            .position(|window| window == kind)
            .expect("the box is in the file");
        let word = name + 4 + at;
        bytes[word..word + 4].copy_from_slice(&value.to_be_bytes());
        bytes
    }

    /// The one frame with an empty time table: `read_sample` panics on it,
    /// which a release build once let end the process.
    pub(crate) fn untimed() -> Vec<u8> {
        // After the name: version and flags, then the entry count.
        patched(one_frame(), b"stts", 4, 0)
    }

    fn checked(bytes: &[u8]) -> Result<(), String> {
        let mp4 = open(Cursor::new(bytes), bytes.len() as u64)?;
        track(&mp4, mp4::TrackType::Video).map(|_| ())
    }

    #[test]
    fn a_whole_video_passes() {
        assert_eq!(checked(&one_frame()), Ok(()));
    }

    #[test]
    fn a_sample_without_a_time_is_refused() {
        assert!(checked(&untimed()).is_err());
    }

    #[test]
    fn a_constant_sample_size_beyond_the_file_is_refused() {
        // After the name: version and flags, then the constant size.
        let huge = patched(one_frame(), b"stsz", 4, u32::MAX);
        assert!(checked(&huge).is_err());
    }

    #[test]
    fn a_forged_sample_count_is_refused_before_anything_allocates_for_it() {
        // A constant size of one byte, and a count far past the file.
        let forged = patched(patched(one_frame(), b"stsz", 4, 1), b"stsz", 8, u32::MAX);
        assert!(checked(&forged).is_err());
    }

    /// The cap alone, on a track whose tables are otherwise sound and whose
    /// samples would fit a large enough file.
    #[test]
    fn the_sample_cap_holds_at_its_edge() {
        let bytes = one_frame();
        let mp4 = open(Cursor::new(&bytes), bytes.len() as u64).unwrap();
        let read = mp4
            .tracks()
            .values()
            .find(|track| track.track_type().ok() == Some(mp4::TrackType::Video))
            .unwrap();
        let claiming = |count: u32| {
            let mut track = mp4::Mp4Track {
                trak: read.trak.clone(),
                trafs: Vec::new(),
                moof_offsets: Vec::new(),
                default_sample_duration: 0,
            };
            let stbl = &mut track.trak.mdia.minf.stbl;
            stbl.stsz.sample_size = 1;
            stbl.stsz.sample_sizes.clear();
            stbl.stsz.sample_count = count;
            stbl.stts.entries.truncate(1);
            stbl.stts.entries[0].sample_count = count;
            check(&track, u64::MAX)
        };
        let cap = MAX_SAMPLES as u32;
        assert_eq!(claiming(cap), Ok(()));
        assert!(claiming(cap + 1).is_err());
    }

    #[test]
    fn a_chunk_of_no_samples_is_refused() {
        // After the name: version and flags, the entry count, then the first
        // entry's first chunk and its samples per chunk.
        let empty = patched(one_frame(), b"stsc", 12, 0);
        assert!(checked(&empty).is_err());
    }

    /// What [`track`] spares the readers: `mp4` itself panics on the file,
    /// and only a panic region (with the release profile unwinding) keeps
    /// that from ending the process.
    #[test]
    fn the_panic_that_ended_release_builds_stays_in_its_region() {
        let bytes = untimed();
        let mut mp4 = open(Cursor::new(&bytes), bytes.len() as u64).unwrap();
        let id = mp4
            .tracks()
            .values()
            .find(|track| track.track_type().ok() == Some(mp4::TrackType::Video))
            .unwrap()
            .track_id();
        let read = crate::contain::contained(|| mp4.read_sample(id, 1).map(|_| ()));
        assert!(read.is_err(), "mp4 panics reading a sample with no time");
    }

    #[test]
    fn a_missing_track_names_its_kind() {
        let bytes = one_frame();
        let mp4 = open(Cursor::new(&bytes), bytes.len() as u64).unwrap();
        assert!(track(&mp4, mp4::TrackType::Audio).is_err());
    }
}
