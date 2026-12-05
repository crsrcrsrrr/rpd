//! Reading whole sound files for the editor's browser (auditioning), and conversion to WAV
//! with optional sample-rate conversion -- above all of the formats Pd can't read (MP3,
//! FLAC, Ogg Vorbis, AAC / M4A, ALAC, MKV / WebM ...), decoded with symphonia.

use std::path::{Path, PathBuf};

/// A decoded file: interleaved samples, channel count, sample rate.
pub struct Sound {
    pub data: Vec<f32>,
    pub ch: usize,
    pub sr: u32,
}

impl Sound {
    pub fn frames(&self) -> usize {
        self.data.len() / self.ch.max(1)
    }
}

/// Formats Pd's soundfiler / readsf~ read themselves.
const NATIVE: &[&str] = &["wav", "wave", "aif", "aiff", "aifc", "caf"];
/// Formats only the converter reads.
const FOREIGN: &[&str] = &["mp3", "mp2", "mp1", "flac", "ogg", "oga", "m4a", "m4b", "mp4", "aac", "alac", "mkv", "mka", "webm"];

/// A sound file Pd can't read: one to convert.
pub fn is_foreign(p: &Path) -> bool {
    ext(p).map(|e| FOREIGN.contains(&e.as_str())).unwrap_or(false)
}

/// Files the browser can play.
pub fn is_sound(p: &Path) -> bool {
    ext(p).map(|e| NATIVE.contains(&e.as_str()) || FOREIGN.contains(&e.as_str())).unwrap_or(false)
}

fn ext(p: &Path) -> Option<String> {
    p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase())
}

pub fn load(p: &Path) -> Result<Sound, String> {
    if matches!(ext(p).as_deref(), Some("wav" | "wave")) {
        // hound first (what the patch objects use); symphonia for the WAV codecs it lacks
        if let Ok((data, spec)) = crate::objects::sf::read_wav(p) {
            return Ok(Sound { data, ch: spec.channels.max(1) as usize, sr: spec.sample_rate });
        }
    }
    decode(p)
}

/// Decode any format symphonia knows.
pub fn decode(p: &Path) -> Result<Sound, String> {
    use symphonia::core::codecs::audio::AudioDecoderOptions;
    use symphonia::core::errors::Error;
    use symphonia::core::formats::probe::Hint;
    use symphonia::core::formats::{FormatOptions, TrackType};
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;

    let err = |e: &dyn std::fmt::Display| format!("{}: {}", p.display(), e);
    let file = std::fs::File::open(p).map_err(|e| err(&e))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(e) = ext(p) {
        hint.with_extension(&e);
    }
    let mut format = symphonia::default::get_probe().probe(&hint, mss, FormatOptions::default(), MetadataOptions::default()).map_err(|e| err(&e))?;
    let track = format.default_track(TrackType::Audio).ok_or_else(|| err(&"no audio track"))?;
    let params = track.codec_params.as_ref().and_then(|c| c.audio()).ok_or_else(|| err(&"no audio track"))?;
    let mut dec = symphonia::default::get_codecs().make_audio_decoder(params, &AudioDecoderOptions::default()).map_err(|e| err(&e))?;
    let id = track.id;
    let (mut data, mut ch, mut sr) = (Vec::new(), 0usize, 0u32);
    let mut buf: Vec<f32> = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            Err(Error::IoError(_)) => break,
            Err(e) => return Err(err(&e)),
        };
        if packet.track_id != id {
            continue;
        }
        match dec.decode(&packet) {
            Ok(b) => {
                if ch == 0 {
                    ch = b.spec().channels().count().max(1);
                    sr = b.spec().rate();
                }
                buf.resize(b.samples_interleaved(), 0.0);
                b.copy_to_slice_interleaved(&mut buf);
                data.extend_from_slice(&buf);
            }
            // a damaged frame: skip it, as players do
            Err(Error::DecodeError(_)) => {}
            Err(e) => return Err(err(&e)),
        }
    }
    if ch == 0 {
        return Err(err(&"no audio"));
    }
    Ok(Sound { data, ch, sr })
}

/// What the browser shows about a file besides its samples: container, codec, bit depth,
/// size and tags.  Read by probing the file (no decoding).
#[derive(Default, Clone)]
pub struct Info {
    /// container, e.g. "WAVE", "FLAC", "OGG"
    pub format: String,
    /// codec, e.g. "pcm_s16le", "mp3", "vorbis"
    pub codec: String,
    pub bits: Option<u32>,
    pub bytes: u64,
    /// from the file's header (0 / None when it doesn't say)
    pub ch: usize,
    pub sr: u32,
    pub frames: Option<u64>,
    /// lossy codecs: the bit rate is worth showing, the bit depth isn't
    pub lossy: bool,
    /// (label, value), title / artist / album ... in that order
    pub tags: Vec<(&'static str, String)>,
}

pub fn info(p: &Path) -> Info {
    use symphonia::core::formats::probe::Hint;
    use symphonia::core::formats::{FormatOptions, TrackType};
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::{MetadataOptions, StandardTag as T};

    let mut inf = Info { bytes: std::fs::metadata(p).map(|m| m.len()).unwrap_or(0), ..Default::default() };
    let Ok(file) = std::fs::File::open(p) else { return inf };
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(e) = ext(p) {
        hint.with_extension(&e);
    }
    let Ok(mut format) = symphonia::default::get_probe().probe(&hint, mss, FormatOptions::default(), MetadataOptions::default()) else {
        inf.format = ext(p).unwrap_or_default().to_ascii_uppercase();
        return inf;
    };
    inf.format = format.format_info().short_name.to_ascii_uppercase();
    let mut tid = None;
    if let Some(t) = format.default_track(TrackType::Audio) {
        tid = Some(t.id as u64);
        inf.frames = t.num_frames;
        if let Some(a) = t.codec_params.as_ref().and_then(|c| c.audio()) {
            inf.bits = a.bits_per_sample;
            inf.ch = a.channels.as_ref().map(|c| c.count()).unwrap_or(0);
            inf.sr = a.sample_rate.unwrap_or(0);
            if let Some(d) = symphonia::default::get_codecs().get_audio_decoder(a.codec) {
                inf.codec = d.codec.info.short_name.to_string();
            }
        }
    }
    let c = inf.codec.as_str();
    if inf.bits.is_none() {
        // float PCM: symphonia names the width in the codec only
        inf.bits = [("f64", 64), ("f32", 32)].iter().find(|f| c.contains(f.0)).map(|f| f.1);
    }
    inf.lossy = !(c.starts_with("pcm") || c == "flac" || c == "alac" || c.is_empty());
    let mut tags = vec![];
    let mut meta = format.metadata();
    if let Some(rev) = meta.skip_to_latest() {
        tags.extend(rev.media.tags.iter().cloned());
        for t in &rev.per_track {
            if Some(t.track_id) == tid {
                tags.extend(t.metadata.tags.iter().cloned());
            }
        }
    }
    const ORDER: &[&str] = &["title", "artist", "album", "date", "genre", "composer", "comment", "encoder"];
    let mut got: Vec<(&'static str, String)> = vec![];
    for t in &tags {
        let (k, v): (&'static str, String) = match &t.std {
            Some(T::TrackTitle(v)) => ("title", v.to_string()),
            Some(T::Artist(v)) => ("artist", v.to_string()),
            Some(T::Album(v)) => ("album", v.to_string()),
            Some(T::RecordingDate(v)) | Some(T::ReleaseDate(v)) => ("date", v.to_string()),
            Some(T::Genre(v)) => ("genre", v.to_string()),
            Some(T::Composer(v)) => ("composer", v.to_string()),
            Some(T::Comment(v)) => ("comment", v.to_string()),
            Some(T::Encoder(v)) => ("encoder", v.to_string()),
            _ => continue,
        };
        let v = v.trim().replace(['\n', '\r', '\0'], " ");
        if !v.is_empty() && !got.iter().any(|g| g.0 == k) {
            got.push((k, v));
        }
    }
    got.sort_by_key(|g| ORDER.iter().position(|o| *o == g.0));
    inf.tags = got;
    inf
}

/// Where the converted file goes: next to `src`, same name (plus "-RATE" when resampled);
/// "-1", "-2"... added if taken, so nothing is overwritten.
pub fn out_path(src: &Path, rate: Option<u32>) -> PathBuf {
    let stem = src.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "sound".into());
    let stem = match rate {
        Some(r) => format!("{}-{}", stem, r),
        None => stem,
    };
    let dir = src.parent().unwrap_or(Path::new("."));
    let mut p = dir.join(format!("{}.wav", stem));
    let mut k = 1;
    while p.exists() {
        p = dir.join(format!("{}-{}.wav", stem, k));
        k += 1;
    }
    p
}

/// Convert a sound file to a 16-bit WAV next to it, at `rate` if given (and different
/// from the file's).  Returns the new file.
pub fn convert(src: &Path, rate: Option<u32>) -> Result<PathBuf, String> {
    let mut s = load(src)?;
    let rate = rate.filter(|&r| r != s.sr);
    if let Some(r) = rate {
        s = resample(&s, r);
    }
    let dst = out_path(src, rate);
    let spec = hound::WavSpec { channels: s.ch as u16, sample_rate: s.sr, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let err = |e: hound::Error| format!("{}: {}", dst.display(), e);
    let mut w = hound::WavWriter::create(&dst, spec).map_err(err)?;
    for &x in &s.data {
        w.write_sample((x.clamp(-1.0, 1.0) * 32767.0).round() as i16).map_err(err)?;
    }
    w.finalize().map_err(err)?;
    Ok(dst)
}

/// zero crossings of the sinc on each side
const TAPS: usize = 32;
/// kernel table points per zero crossing
const PHASES: usize = 256;

/// Band-limited resampling: a Blackman-windowed sinc, its cutoff lowered to the new
/// Nyquist frequency when going down.
pub fn resample(s: &Sound, to: u32) -> Sound {
    if to == s.sr || s.sr == 0 || to == 0 {
        return Sound { data: s.data.clone(), ch: s.ch, sr: s.sr };
    }
    let ratio = to as f64 / s.sr as f64;
    let cut = ratio.min(1.0);
    // the kernel over 0..TAPS zero crossings (symmetric), one extra point for interpolation
    let n = TAPS * PHASES + 2;
    let table: Vec<f64> = (0..n)
        .map(|k| {
            let x = k as f64 / PHASES as f64;
            if x >= TAPS as f64 {
                return 0.0;
            }
            let sinc = if x == 0.0 { 1.0 } else { (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x) };
            let t = 0.5 + 0.5 * x / TAPS as f64; // 0.5 at the centre, 1 at the edge
            let w = 0.42 - 0.5 * (2.0 * std::f64::consts::PI * t).cos() + 0.08 * (4.0 * std::f64::consts::PI * t).cos();
            sinc * w
        })
        .collect();
    let kern = |d: f64| {
        // d: distance in zero crossings of the (lowered) cutoff
        let p = d.abs() * PHASES as f64;
        let i = p as usize;
        if i + 1 >= n {
            return 0.0;
        }
        let f = p - i as f64;
        table[i] + (table[i + 1] - table[i]) * f
    };
    let (ch, nin) = (s.ch, s.frames());
    let nout = ((nin as f64) * ratio).round() as usize;
    let reach = (TAPS as f64 / cut).ceil() as isize;
    let mut out = vec![0.0f32; nout * ch];
    for j in 0..nout {
        let t = j as f64 / ratio; // position in input frames
        let c0 = t.floor() as isize;
        let (lo, hi) = ((c0 - reach + 1).max(0), (c0 + reach).min(nin as isize - 1));
        let mut acc = vec![0.0f64; ch];
        for i in lo..=hi {
            let w = kern((t - i as f64) * cut);
            if w != 0.0 {
                let base = i as usize * ch;
                for (a, &x) in acc.iter_mut().zip(&s.data[base..base + ch]) {
                    *a += w * x as f64;
                }
            }
        }
        for c in 0..ch {
            out[j * ch + c] = (acc[c] * cut) as f32;
        }
    }
    Sound { data: out, ch, sr: to }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_dont_overwrite() {
        let dir = std::env::temp_dir().join(format!("rpd-sound-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("song.mp3");
        assert_eq!(out_path(&src, None), dir.join("song.wav"));
        std::fs::write(dir.join("song.wav"), b"").unwrap();
        assert_eq!(out_path(&src, None), dir.join("song-1.wav"));
        assert_eq!(out_path(&src, Some(48000)), dir.join("song-48000.wav"));
        let _ = std::fs::remove_dir_all(dir);
    }

    fn sine(sr: u32, hz: f64, secs: f64) -> Sound {
        let n = (sr as f64 * secs) as usize;
        Sound { data: (0..n).map(|i| (2.0 * std::f64::consts::PI * hz * i as f64 / sr as f64).sin() as f32 * 0.5).collect(), ch: 1, sr }
    }

    /// amplitude of `hz` in s (one-bin DFT over the middle, away from the edges)
    fn level(s: &Sound, hz: f64) -> f64 {
        let n = s.data.len();
        let (a, b) = (n / 4, 3 * n / 4);
        let (mut re, mut im) = (0.0, 0.0);
        for i in a..b {
            let ph = 2.0 * std::f64::consts::PI * hz * i as f64 / s.sr as f64;
            re += s.data[i] as f64 * ph.cos();
            im += s.data[i] as f64 * ph.sin();
        }
        2.0 * (re * re + im * im).sqrt() / (b - a) as f64
    }

    #[test]
    fn resample_keeps_pitch_and_level() {
        for (from, to) in [(44100, 48000), (48000, 44100), (22050, 96000)] {
            let r = resample(&sine(from, 1000.0, 0.5), to);
            assert_eq!(r.sr, to);
            assert!((r.data.len() as f64 - to as f64 * 0.5).abs() <= 1.0);
            let l = level(&r, 1000.0);
            assert!((l - 0.5).abs() < 0.005, "{} -> {}: level {}", from, to, l);
        }
    }

    #[test]
    fn resample_down_removes_what_cannot_be_kept() {
        // 20 kHz at 48k, down to 22050 (Nyquist 11025): must not fold back to 2050 Hz
        let r = resample(&sine(48000, 20000.0, 0.5), 22050);
        let alias = level(&r, 22050.0 - 20000.0);
        assert!(alias < 0.001, "alias {}", alias);
    }
}


/// Per channel, `n` (min, max) pairs over equal stretches of the file: enough to draw a
/// waveform at any width up to `n` pixels.
pub fn peaks(s: &Sound, n: usize) -> Vec<Vec<(f32, f32)>> {
    let (ch, frames) = (s.ch.max(1), s.frames());
    let mut out = vec![vec![(0f32, 0f32); n]; ch];
    if frames == 0 {
        return out;
    }
    for b in 0..n {
        let a = b * frames / n;
        let z = ((b + 1) * frames / n).max(a + 1).min(frames);
        for (c, lane) in out.iter_mut().enumerate() {
            let (mut lo, mut hi) = (0f32, 0f32);
            for f in a..z {
                let x = s.data[f * ch + c];
                lo = lo.min(x);
                hi = hi.max(x);
            }
            lane[b] = (lo, hi);
        }
    }
    out
}
