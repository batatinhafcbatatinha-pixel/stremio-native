//! What a stream row's text says about the file (resolution, HDR, codec,
//! source, audio, size, seeders, debrid cache), and the sorts of the details
//! page, "Melhor combinação" included. The same rules as the web, TV and
//! Android apps (stremio-web src/common/sourceIntelligence/rank.js).

use regex::Regex;
use std::sync::LazyLock;
use stremio_mobile::app::seeders;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Debrid {
    Cached,
    Uncached,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct StreamInfo {
    pub resolution: Option<u32>,
    pub hdr: Option<&'static str>,
    pub codec: Option<&'static str>,
    pub source: Option<&'static str>,
    pub audio: Option<String>,
    pub size_bytes: Option<u64>,
    pub seeders: Option<u32>,
    pub portuguese_audio: bool,
    /// Only foreign audio for this user: a Russian or other-language release.
    pub foreign: bool,
    /// The torrent holds many films (a pack): its seeders are the pack's.
    pub pack: bool,
    pub title: Option<String>,
    pub debrid: Option<Debrid>,
    pub torrent: bool,
}

macro_rules! re {
    ($name:ident, $pattern:literal) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($pattern).unwrap());
    };
}

re!(RES_2160, r"(?i)\b(2160p|4k|uhd)\b");
re!(RES_P, r"(?i)\b(1080|720|576|480|360)p\b");
re!(DV, r"(?i)\b(dv|dovi|dolby[ .]?vision)\b");
re!(HDR10P, r"(?i)\bhdr10(\+|plus)");
re!(HDR10, r"(?i)\bhdr10\b");
re!(HDR, r"(?i)\bhdr\b");
re!(HLG, r"(?i)\bhlg\b");
re!(HEVC, r"(?i)\b(hevc|[xh][ .]?265)\b");
re!(AV1, r"(?i)\bav1\b");
re!(VP9, r"(?i)\bvp9\b");
re!(AVC, r"(?i)\b(avc|[xh][ .]?264)\b");
re!(REMUX, r"(?i)\bremux\b");
re!(BLURAY, r"(?i)\b(blu-?ray|bdrip|brrip|bdremux|bd)\b");
re!(WEBDL, r"(?i)\bweb[ .-]?dl\b");
re!(WEBRIP, r"(?i)\bweb[ .-]?rip\b|\bweb\b");
re!(HDTV, r"(?i)\bhdtv\b");
re!(HDRIP, r"(?i)\b(hdrip|dvdrip|dvd)\b");
re!(CAM, r"(?i)\b(cam|camrip|hdcam|ts|telesync|hdts)\b");
re!(ATMOS, r"(?i)\batmos\b");
re!(TRUEHD, r"(?i)\btrue-?hd\b");
re!(DTS, r"(?i)\bdts(-?hd|-?x)?\b");
re!(DDP, r"(?i)\b(ddp|dd\+|e-?ac-?3)");
re!(DD, r"(?i)\b(dd|ac-?3)\b");
re!(AAC, r"(?i)\baac\b");
re!(CHANNELS, r"\b([257])[ .]([01])\b");
re!(SIZE, r"(?i)([\d.,]+)\s*(TB|GB|MB)\b");
re!(SEEDS, r"👤\s*(\d+)");
re!(PORTUGUESE, r"(?i)\b(dublado|dual[ .-]?[áa]udio|pt-?br|portugu[eê]s|nacional)\b");
re!(PORTUGUESE_FLAG, r"🇧🇷|🇵🇹");
re!(ENGLISH, r"(?i)🇬🇧|🇺🇸|\b(eng|english|original)\b");
re!(FLAG, r"[\u{1F1E6}-\u{1F1FF}]{2}");
re!(CYRILLIC, r"[\u{0400}-\u{04FF}]");
re!(PACK, r"(?i)\b(collection|cole[çc][ãa]o|pack|trilog(y|ia)|quadrilogy|saga|part \d+ of \d+|\d{2,} (movies|films|videos|filmes))\b");
re!(CACHED, r"\[(RD|AD|PM|TB|DL|ED|OC|PP)\+\]|⚡");
re!(UNCACHED, r"(?i)\[(RD|AD|PM|TB|DL|ED|OC|PP)\s*(⬇️?|download)\]");
re!(LEADING_ICON, r"^[\p{So}\u{FE0F}\s]+");

impl StreamInfo {
    /// `name` and `description` of the stream; `torrent` when it is one.
    pub fn parse(name: &str, description: &str, torrent: bool) -> StreamInfo {
        let text = format!("{name}\n{description}");
        let has = |re: &Regex| re.is_match(&text);
        let resolution = if has(&RES_2160) {
            Some(2160)
        } else {
            RES_P.captures(&text).and_then(|c| c[1].parse().ok())
        };
        let hdr = if has(&DV) {
            Some("DV")
        } else if has(&HDR10P) {
            Some("HDR10+")
        } else if has(&HDR10) {
            Some("HDR10")
        } else if has(&HLG) {
            Some("HLG")
        } else if has(&HDR) {
            Some("HDR")
        } else {
            None
        };
        let codec = [(&*AV1, "AV1"), (&*VP9, "VP9"), (&*HEVC, "HEVC"), (&*AVC, "H.264")]
            .into_iter()
            .find(|(re, _)| has(re))
            .map(|(_, n)| n);
        let source = [
            (&*REMUX, "REMUX"),
            (&*WEBDL, "WEB-DL"),
            (&*BLURAY, "BluRay"),
            (&*WEBRIP, "WEBRip"),
            (&*HDTV, "HDTV"),
            (&*HDRIP, "HDRip"),
            (&*CAM, "CAM"),
        ]
        .into_iter()
        .find(|(re, _)| has(re))
        .map(|(_, n)| n);
        let audio_name = [(&*ATMOS, "Atmos"), (&*TRUEHD, "TrueHD"), (&*DTS, "DTS"), (&*DDP, "DD+"), (&*DD, "DD"), (&*AAC, "AAC")]
            .into_iter()
            .find(|(re, _)| has(re))
            .map(|(_, n)| n);
        let channels = CHANNELS.captures(&text).map(|c| format!("{}.{}", &c[1], &c[2]));
        let audio = match (audio_name, channels) {
            (None, None) => None,
            (a, c) => Some([a.map(str::to_owned), c].into_iter().flatten().collect::<Vec<_>>().join(" ")),
        };
        let size_bytes = SIZE.captures_iter(&text).last().and_then(|c| {
            let n: f64 = c[1].replace(',', ".").parse().ok()?;
            let unit = match c[2].to_ascii_uppercase().as_str() {
                "TB" => 1e12,
                "GB" => 1e9,
                _ => 1e6,
            };
            Some((n * unit) as u64)
        });
        let flags = FLAG.find_iter(&text).count();
        let portuguese_audio = has(&PORTUGUESE) || (has(&PORTUGUESE_FLAG) && flags <= 3);
        let title = description
            .lines()
            .map(|line| LEADING_ICON.replace(line, "").trim().to_owned())
            .find(|line| !line.is_empty() && !line.contains('👤') && !line.contains('💾'));
        let release = title.as_deref().unwrap_or(name);
        // A release named in Cyrillic (Russian trackers) with no Portuguese:
        // its first audio track is a Russian dub.
        let foreign = !portuguese_audio && CYRILLIC.is_match(release);
        StreamInfo {
            resolution,
            hdr,
            codec,
            source,
            audio,
            size_bytes,
            seeders: SEEDS.captures(&text).and_then(|c| c[1].parse().ok()),
            portuguese_audio,
            foreign,
            pack: PACK.is_match(release),
            title,
            debrid: if CACHED.is_match(name) {
                Some(Debrid::Cached)
            } else if UNCACHED.is_match(name) {
                Some(Debrid::Uncached)
            } else {
                None
            },
            torrent,
        }
    }

    /// Video bitrate (Mbps) from the size and the runtime; None when unknown or absurd.
    pub fn bitrate_mbps(&self, runtime_ms: Option<u64>) -> Option<f64> {
        let size = self.size_bytes? as f64;
        let runtime = runtime_ms.filter(|&r| r > 0)? as f64;
        Some(size * 8.0 / (runtime / 1000.0) / 1e6).filter(|m| *m > 0.3 && *m < 150.0)
    }

    /// Whether `seeders`, counted now, cannot feed this torrent (the addon's
    /// own number says how far that count is trusted). mpv decodes every
    /// format, so on a computer nothing else makes a source useless.
    pub fn starved(&self, seeders: u32, listed: Option<u32>, runtime_ms: Option<u64>) -> bool {
        let mbps = self.bitrate_mbps(runtime_ms).unwrap_or(match self.resolution.unwrap_or(480) {
            r if r >= 2160 => 20.0,
            r if r >= 1080 => 8.0,
            r if r >= 720 => 4.0,
            _ => 1.5,
        });
        self.torrent && self.debrid != Some(Debrid::Cached) && seeders::too_few(seeders, listed.unwrap_or(0), mbps)
    }

    fn uncached_torrent(&self) -> bool {
        self.debrid != Some(Debrid::Cached) && (self.torrent || self.seeders.is_some())
    }

    pub fn quality_score(&self) -> f64 {
        let source = match self.source {
            Some("REMUX") => 6.0,
            Some("BluRay") => 5.0,
            Some("WEB-DL") => 4.0,
            Some("WEBRip") => 3.0,
            Some("HDTV") => 2.0,
            Some("CAM") => -10.0,
            _ => 2.0,
        };
        self.resolution.unwrap_or(600) as f64 / 100.0
            + if self.hdr.is_some() { 3.0 } else { 0.0 }
            + if self.hdr == Some("DV") { 1.0 } else { 0.0 }
            + source
            + self.size_bytes.map(|s| (s as f64 / (8.0 * 1024.0 * 1024.0 * 1024.0)).min(4.0)).unwrap_or(0.0)
    }

    /// Best combination: the best picture and bitrate that will play without
    /// stopping on this connection, from the swarm most likely to be alive.
    pub fn best_score(&self, runtime_ms: Option<u64>, internet_mbps: f64) -> f64 {
        let bitrate = self.bitrate_mbps(runtime_ms).unwrap_or(match self.resolution.unwrap_or(720) {
            r if r >= 2160 => 20.0,
            r if r >= 1080 => 8.0,
            r if r >= 720 => 4.0,
            _ => 1.5,
        });
        let torrent = self.uncached_torrent();
        let listed = if self.pack { PACK_SHARE } else { 1.0 } * self.seeders.unwrap_or(UNKNOWN_SEEDERS) as f64;
        let arrival = if torrent { torrent_mbps(listed, internet_mbps) } else { internet_mbps };
        // What would stop to load is out of the running; the further, the lower.
        let headroom = arrival / (bitrate * if torrent { TORRENT_HEADROOM } else { LINK_HEADROOM });
        let stalls = if headroom >= 1.0 { 0.0 } else { STALL_PENALTY + 40.0 * (1.0 - headroom) };
        let swarm = if torrent {
            8.0 * (alive_chance(listed) - 1.0) - if self.seeders == Some(0) { 10.0 } else { 0.0 }
        } else {
            2.0
        };
        let issues = if self.debrid == Some(Debrid::Uncached) { 6.0 } else { 0.0 }
            + if self.foreign { FOREIGN_PENALTY } else { 0.0 }
            - if self.portuguese_audio { 2.0 } else { 0.0 };
        self.quality_score() + 2.0 * (1.0 + bitrate).log2() + swarm - stalls - issues
    }
}

// Measured on real swarms (33 Torrentio torrents downloaded for 50 s each on
// a 60 Mbps line); the same constants as the web, TV and Android apps. With 15
// listed seeders or fewer most sent nothing; 16 to 60 sent about 10 Mbps in a
// bad case (the worst quarter), more than 60 about 23.
/// What a large swarm delivers in a bad case, as a share of the line.
pub const TORRENT_SHARE: f64 = 0.4;
/// Margin over the bitrate: small for torrents (already a bad case), larger
/// for links (the line speed is learnt from peaks).
pub const TORRENT_HEADROOM: f64 = 1.2;
pub const LINK_HEADROOM: f64 = 1.5;
/// Losing to any file that plays: more than 4K and HDR add.
pub const STALL_PENALTY: f64 = 25.0;
/// Packs (dozens of films): none sent the film asked for.
pub const PACK_SHARE: f64 = 0.02;
/// Seeders unknown: a modest swarm.
pub const UNKNOWN_SEEDERS: u32 = 20;
/// A Russian (or other foreign-first) release for a Portuguese-speaking user.
pub const FOREIGN_PENALTY: f64 = 10.0;

/// A torrent's arrival in a bad case.
pub fn torrent_mbps(listed: f64, internet_mbps: f64) -> f64 {
    if listed <= 5.0 { 0.0 } else { TORRENT_SHARE * internet_mbps * (1.0 - (-(listed - 5.0) / 40.0).exp()) }
}

/// How likely a swarm is alive at all.
pub fn alive_chance(listed: f64) -> f64 {
    if listed <= 5.0 { 0.0 } else { 1.0 - (-(listed - 5.0) / 25.0).exp() }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    Recommended,
    Best,
    Addon,
    Quality,
    Seeders,
    Size,
}

/// Indices of `streams` in the order of `sort` (ties keep the addon order).
pub fn rank(streams: &[StreamInfo], sort: Sort, runtime_ms: Option<u64>, internet_mbps: f64) -> Vec<usize> {
    let mut order: Vec<usize> = (0..streams.len()).collect();
    let key = |i: usize| -> f64 {
        let s = &streams[i];
        match sort {
            Sort::Addon => 0.0,
            Sort::Best | Sort::Recommended => s.best_score(runtime_ms, internet_mbps),
            Sort::Quality => s.quality_score(),
            Sort::Seeders => s.seeders.map(|n| n as f64).unwrap_or(-1.0),
            Sort::Size => -(s.size_bytes.map(|b| b as f64).unwrap_or(f64::INFINITY)),
        }
    };
    order.sort_by(|&a, &b| key(b).partial_cmp(&key(a)).unwrap_or(std::cmp::Ordering::Equal).then(a.cmp(&b)));
    order
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1024 * 1024 * 1024;

    fn torrent(resolution: u32, size_gb: f64, seeders: u32) -> StreamInfo {
        StreamInfo {
            resolution: Some(resolution),
            source: Some("BluRay"),
            size_bytes: Some((size_gb * GB as f64) as u64),
            seeders: Some(seeders),
            torrent: true,
            ..Default::default()
        }
    }

    #[test]
    fn reads_a_torrentio_row() {
        let s = StreamInfo::parse(
            "Torrentio\n4k HDR",
            "Bad Santa 2003 UNRATED 2160p HDR10 HEVC DTS-HD 5.1\n👤 27 💾 17.4 GB ⚙️ ThePirateBay",
            true,
        );
        assert_eq!(s.resolution, Some(2160));
        assert_eq!(s.hdr, Some("HDR10"));
        assert_eq!(s.codec, Some("HEVC"));
        assert_eq!(s.seeders, Some(27));
        assert_eq!(s.size_bytes, Some(17_400_000_000));
        assert!(!s.foreign && !s.pack);
    }

    #[test]
    fn a_starved_4k_torrent_loses_to_a_seeded_1080p() {
        // The phone case: 9.3 GB 4K with 19 seeders stopped every few seconds.
        let all = [torrent(2160, 9.3, 19), torrent(1080, 3.9, 69)];
        assert_eq!(rank(&all, Sort::Best, Some(92 * 60_000), 60.0)[0], 1);
    }

    #[test]
    fn starved_by_the_seeders_there_are_now() {
        let remux = torrent(1080, 25.0, 5);
        let film = Some(92 * 60_000);
        assert!(remux.starved(1, Some(5), film));
        assert!(!remux.starved(20, Some(5), film));
        assert!(!remux.starved(1, Some(80), film));
        assert!(!StreamInfo { debrid: Some(Debrid::Cached), ..remux }.starved(0, Some(5), film));
    }

    #[test]
    fn russian_releases_and_packs_lose_their_edge() {
        let ru = StreamInfo::parse("Torrentio\n1080p", "Плохой Санта / Bad Santa [2003 BDRip 1080p] AVO\n👤 68 💾 9.2 GB", true);
        assert!(ru.foreign);
        let pack = StreamInfo::parse("Torrentio\n1080p", "262 Highly Rated Christmas Videos - Part 1 of 4\nBad Santa 1080p\n👤 808 💾 1.5 GB", true);
        assert!(pack.pack);
    }
}
