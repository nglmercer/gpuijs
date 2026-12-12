use std::collections::HashSet;

use gpui::px;
use serde_json::json;

use crate::css::{Env, FontFace, warn_once};

use super::Root;
use super::images::{css_asset, decode_base64, file_url_path, percent_decode};

/// Advance widths of printable ASCII in the UI font, in ems, regular and bold: JS measures text
/// synchronously from them (Recharts sizes axis labels that way), so they go out before anything.
pub(super) fn text_metrics(cx: &gpui::App) -> serde_json::Value {
    let text = cx.text_system();
    let widths = |weight| {
        let id = text.resolve_font(&gpui::Font {
            weight,
            ..gpui::font(".SystemUIFont")
        });
        (' '..='~')
            .map(|c| {
                text.advance(id, px(100.0), c)
                    .map_or(0.55, |s| f32::from(s.width) / 100.0)
            })
            .collect::<Vec<f32>>()
    };
    json!({ "t": "metrics", "regular": widths(gpui::FontWeight::NORMAL), "bold": widths(gpui::FontWeight::BOLD), "cssInspection": true })
}

/// A face's identity for "already loaded" purposes: its whole descriptor (family, srcs, weight,
/// style, media), so a re-parsed stylesheet still recognizes it even if faces moved or one was
/// removed, while the same file at another weight or behind another `@media` is its own face.
pub(super) fn font_face_key(face: &FontFace) -> String {
    format!("{face:?}")
}

/// What a face's next src needs (see `claim_font_src`).
#[derive(Debug, PartialEq)]
enum FontClaim {
    /// Register this src, claimed in `tried`: it is attempted once, whether it loads or not.
    Load(String),
    /// A src already registered (`loaded`) serves this face too: it counts as loaded for the
    /// face without registering the same bytes again (fontdb does not dedupe).
    Reuse,
}

/// The face's next action, in `src` order: `Reuse` at the first already-registered src, else
/// the first src not tried yet, marked tried whether it loads or not (a failed src falls
/// through to the next in the same pass and is never retried, by any face). `None` once the
/// face already loaded (`done`, see `finish_font_face`) or every src was tried and failed —
/// the face's remaining fallbacks are never claimed, but they stay untried for other faces
/// that list them, unlike the one global `tried` set this used to also record them in.
fn claim_font_src(
    tried: &mut HashSet<String>,
    loaded: &HashSet<String>,
    done: &HashSet<String>,
    face: &FontFace,
) -> Option<FontClaim> {
    if done.contains(&font_face_key(face)) {
        return None;
    }
    for src in &face.srcs {
        if loaded.contains(src) {
            return Some(FontClaim::Reuse);
        }
        if tried.insert(src.clone()) {
            return Some(FontClaim::Load(src.clone()));
        }
    }
    None
}

/// Marks a face one of whose srcs loaded (registered, or reused): a later pass (a resize
/// re-registers media-gated faces) must never register one of its fallbacks beside the src
/// that loaded, merging a second font into the family. Per-face only — the fallbacks
/// themselves are not marked tried, so a different face sharing one can still load it.
fn finish_font_face(done: &mut HashSet<String>, face: &FontFace) {
    done.insert(font_face_key(face));
}

/// A `@font-face` `src` url() as font bytes: a `data:` URL's, or a local file's (see `css_asset`:
/// under public/, else as a path, relative ones against the host's working directory).
// shortcut: http(s) fonts aren't fetched: gpui's client here is the null one, and no other
// blocking client is in the dependency tree.
fn font_bytes(src: &str) -> Option<Vec<u8>> {
    if let Some(url) = src.strip_prefix("data:") {
        let (head, body) = url.split_once(',')?;
        let bytes = match head.strip_suffix(";base64") {
            Some(_) => decode_base64(body),
            None => Some(percent_decode(body)),
        };
        return bytes
            .or_else(|| {
                warn_once("@font-face data: url that cannot be decoded");
                None
            })
            .and_then(sfnt_bytes);
    }
    if src.starts_with("http://") || src.starts_with("https://") {
        warn_once("@font-face with an http(s) src (only local files and data: urls are loaded)");
        return None;
    }
    let path = file_url_path(src).or_else(|| css_asset(src))?;
    match std::fs::read(&path) {
        Ok(bytes) => sfnt_bytes(bytes),
        Err(e) => {
            warn_once(&format!("@font-face could not be read: {}: {e}", path.display()));
            None
        }
    }
}

/// Font bytes as raw sfnt, as fontdb parses only raw sfnt (`ttf_parser::RawFace::parse`):
/// a WOFF1 container is inflated to sfnt, a WOFF2 container is rejected (no lightweight
/// pure-Rust decoder with its glyf/loca transforms is in the tree), anything else passes
/// through — unless it is no sfnt at all, which is rejected too (see `valid_sfnt`), so a
/// corrupt file falls through to the face's next src like a missing one.
fn sfnt_bytes(bytes: Vec<u8>) -> Option<Vec<u8>> {
    let sfnt = match bytes.get(..4) {
        Some(b"wOFF") => woff1_to_sfnt(&bytes).or_else(|| {
            warn_once("@font-face woff file that cannot be decompressed");
            None
        }),
        Some(b"wOF2") => {
            warn_once("@font-face woff2 fonts are not supported (use woff, ttf or otf)");
            None
        }
        _ => Some(bytes),
    }?;
    // On Linux fontdb skips unparseable faces without error, so `add_fonts` would report a
    // corrupt src loaded and the face's fallback would never be tried: reject it here.
    match valid_sfnt(&sfnt) {
        true => Some(sfnt),
        false => {
            warn_once("@font-face file that is not a valid font");
            None
        }
    }
}

/// Whether bytes start an sfnt font fontdb could parse a face from: a known version tag
/// (`0x00010000`, `OTTO`, `true`, `typ1`, or a `ttcf` collection holding such a face) and a
/// table directory that fits in the bytes, each table within them. fontdb is not a direct
/// dependency, so this sniff stands in for parsing; it only has to tell a corrupt file
/// from a font.
fn valid_sfnt(bytes: &[u8]) -> bool {
    let u32be = |at: usize| -> Option<u32> {
        Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
    };
    let u16be = |at: usize| -> Option<u16> {
        Some(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
    };
    // One face at `at`: tag, table count, and a directory whose tables lie in the bytes.
    let face_ok = |at: usize| -> bool {
        if !matches!(
            bytes.get(at..at + 4),
            Some(b"\x00\x01\x00\x00" | b"OTTO" | b"true" | b"typ1")
        ) {
            return false;
        }
        let Some(num_tables) = u16be(at + 4).map(usize::from).filter(|n| *n > 0) else {
            return false;
        };
        if at + 12 + 16 * num_tables > bytes.len() {
            return false;
        }
        (0..num_tables).all(|i| {
            let record = at + 12 + 16 * i;
            let (Some(offset), Some(length)) = (u32be(record + 8), u32be(record + 12)) else {
                return false;
            };
            (offset as usize)
                .checked_add(length as usize)
                .is_some_and(|end| end <= bytes.len())
        })
    };
    if matches!(bytes.get(..4), Some(b"ttcf")) {
        // A collection is usable when a face in it parses (fontdb registers each that does).
        let Some(num_fonts) = u32be(8).map(|n| n as usize).filter(|n| *n > 0) else {
            return false;
        };
        if 12 + 4 * num_fonts > bytes.len() {
            return false;
        }
        (0..num_fonts).any(|i| u32be(12 + 4 * i).is_some_and(|at| face_ok(at as usize)))
    } else {
        face_ok(0)
    }
}

/// A WOFF1 container as raw sfnt: tables are zlib-inflated unless stored literally
/// (compressed length equal to original), then laid out behind an sfnt directory.
fn woff1_to_sfnt(data: &[u8]) -> Option<Vec<u8>> {
    use std::io::Read as _;
    let u32be = |at: usize| -> Option<u32> {
        Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
    };
    let u16be = |at: usize| -> Option<u16> {
        Some(u16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?))
    };
    if data.len() < 44 || &data[..4] != b"wOFF" {
        return None;
    }
    let flavor = u32be(4)?;
    let num_tables = u16be(12)? as usize;
    if num_tables == 0 || data.len() < 44 + 20 * num_tables {
        return None;
    }
    let mut tables = Vec::with_capacity(num_tables);
    for i in 0..num_tables {
        let at = 44 + 20 * i;
        let tag: [u8; 4] = data.get(at..at + 4)?.try_into().ok()?;
        let offset = u32be(at + 4)? as usize;
        let comp_len = u32be(at + 8)? as usize;
        let orig_len = u32be(at + 12)? as usize;
        let checksum = u32be(at + 16)?;
        let stored = data.get(offset..offset + comp_len)?;
        let table = match comp_len == orig_len {
            true => stored.to_vec(),
            false => {
                let mut table = Vec::with_capacity(orig_len);
                flate2::read::ZlibDecoder::new(stored)
                    .take(orig_len as u64 + 1)
                    .read_to_end(&mut table)
                    .ok()?;
                if table.len() != orig_len {
                    return None;
                }
                table
            }
        };
        tables.push((tag, checksum, table));
    }
    // sfnt header search parameters for num_tables directory entries.
    let entry_selector = usize::BITS - num_tables.leading_zeros() - 1;
    let search_range = (1usize << entry_selector) * 16;
    let mut out = Vec::new();
    out.extend_from_slice(&flavor.to_be_bytes());
    out.extend_from_slice(&(num_tables as u16).to_be_bytes());
    out.extend_from_slice(&(search_range as u16).to_be_bytes());
    out.extend_from_slice(&(entry_selector as u16).to_be_bytes());
    out.extend_from_slice(&((num_tables * 16 - search_range) as u16).to_be_bytes());
    // Table offsets, each aligned to 4 bytes after the header and directory.
    let mut offsets = Vec::with_capacity(num_tables);
    let mut at = 12 + 16 * num_tables;
    for (_, _, table) in &tables {
        at = at.div_ceil(4) * 4;
        offsets.push(at);
        at += table.len();
    }
    for ((tag, checksum, table), offset) in tables.iter().zip(&offsets) {
        out.extend_from_slice(tag);
        out.extend_from_slice(&checksum.to_be_bytes());
        out.extend_from_slice(&(*offset as u32).to_be_bytes());
        out.extend_from_slice(&(table.len() as u32).to_be_bytes());
    }
    for ((_, _, table), offset) in tables.iter().zip(&offsets) {
        out.resize(*offset, 0);
        out.extend_from_slice(table);
    }
    Some(out)
}

impl Root {
    /// Registers the sheet's `@font-face` faces not attempted yet, before the next restyle shapes
    /// text with them. gpui matches a family on the font file's internal name, its weight and
    /// its style within the family, so registration is just feeding it the bytes: a `@font-face`
    /// family that differs from the file's own name (allowed in CSS) cannot be aliased here.
    /// Each face's srcs are tried in order until one loads; a face is attempted once all fail
    /// or one succeeds. A face inside `@media` registers only when the media matches `env`
    /// (the window's env at registration; resizing to match registers it later, and a registered
    /// face is never unregistered).
    pub(super) fn register_fonts(&mut self, cx: &gpui::App, env: Option<Env>) {
        let faces = self.sheet.fonts.clone();
        let text = cx.text_system();
        for face in faces {
            if !face.media.is_empty()
                && env.is_none_or(|env| !crate::css::media_matches(&face.media, &env))
            {
                continue;
            }
            let mut loaded = false;
            let mut error = None;
            while let Some(claim) = claim_font_src(
                &mut self.fonts_tried,
                &self.fonts_loaded,
                &self.fonts_done,
                &face,
            ) {
                // An already-registered src serves this face too, without registering it again.
                let src = match claim {
                    FontClaim::Reuse => {
                        loaded = true;
                        break;
                    }
                    FontClaim::Load(src) => src,
                };
                let Some(bytes) = font_bytes(&src) else {
                    continue;
                };
                match text.add_fonts(vec![std::borrow::Cow::Owned(bytes)]) {
                    Ok(()) => {
                        self.fonts_loaded.insert(src);
                        loaded = true;
                        break;
                    }
                    Err(e) => error = Some(e.to_string()),
                }
            }
            if !loaded {
                if let Some(e) = error {
                    warn_once(&format!("@font-face {} could not be loaded: {e}", face.family));
                }
                continue;
            }
            finish_font_face(&mut self.fonts_done, &face);
            // A family asked about before this face arrived was cached as missing.
            self.font_ch.borrow_mut().remove(&face.family);
            if !text.all_font_names().iter().any(|n| n == &face.family) {
                warn_once(&format!(
                    "@font-face family `{}` differs from the font file's own name, so `font-family: {}` cannot match it",
                    face.family, face.family
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A one-table sfnt `valid_sfnt` accepts, for the font-loading tests.
    fn minimal_sfnt() -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        bytes.extend_from_slice(&1u16.to_be_bytes()); // numTables
        bytes.resize(12, 0); // searchRange, entrySelector and rangeShift, which nothing reads
        bytes.extend_from_slice(b"head");
        bytes.extend_from_slice(&0u32.to_be_bytes()); // checksum
        bytes.extend_from_slice(&28u32.to_be_bytes()); // offset: behind the one directory entry
        bytes.extend_from_slice(&4u32.to_be_bytes()); // length
        bytes.extend_from_slice(b"data");
        bytes
    }

    #[test]
    fn font_bytes_load_data_and_file_urls_only() {
        let font = minimal_sfnt();
        // A data: url's bytes, percent-encoded as a `data:,` url carries them.
        let encoded = font.iter().map(|b| format!("%{b:02X}")).collect::<String>();
        assert_eq!(font_bytes(&format!("data:font/ttf,{encoded}")).unwrap(), font);
        assert!(font_bytes("data:font/ttf;base64,YWJj").is_none(), "abc is no font");
        assert!(font_bytes("https://example.test/font.woff2").is_none(), "no http client");
        // A file: url, as css_asset resolves plain paths too (see its own tests elsewhere);
        // a file that reads fine but is no font falls through like a missing one.
        let path = std::env::temp_dir().join(format!("gpuijs font {}.ttf", std::process::id()));
        std::fs::write(&path, &font).unwrap();
        let url_path = path.display().to_string().replace('\\', "/").replace(' ', "%20");
        let url = if cfg!(windows) && !url_path.starts_with('/') {
            format!("file:///{url_path}")
        } else {
            format!("file://{url_path}")
        };
        assert_eq!(font_bytes(&url).unwrap(), font);
        std::fs::write(&path, b"font bytes").unwrap();
        assert!(font_bytes(&url).is_none(), "bytes that are no font are rejected");
        std::fs::remove_file(path).unwrap();
        assert!(font_bytes("file:///gpuijs-no-such-font.ttf").is_none());
    }

    #[test]
    fn sfnt_validation_accepts_fonts_and_rejects_garbage() {
        assert!(valid_sfnt(&minimal_sfnt()), "a plain ttf");
        for tag in [b"OTTO".as_slice(), b"true".as_slice(), b"typ1".as_slice()] {
            let mut font = minimal_sfnt();
            font[..4].copy_from_slice(tag);
            assert!(valid_sfnt(&font), "{tag:?} is a font tag");
        }
        assert!(!valid_sfnt(b""), "empty");
        assert!(!valid_sfnt(b"plain sfnt bytes"), "no font tag");
        assert!(!valid_sfnt(b"\x00\x01\x00\x00"), "header truncated");
        // numTables claims a second directory entry the bytes have no room for.
        let mut font = minimal_sfnt();
        font[4..6].copy_from_slice(&2u16.to_be_bytes());
        assert!(!valid_sfnt(&font), "directory past the bytes");
        let mut font = minimal_sfnt();
        font[4..6].copy_from_slice(&0u16.to_be_bytes());
        assert!(!valid_sfnt(&font), "no tables");
        // The one table runs past the end of a truncated file.
        let mut font = minimal_sfnt();
        font.truncate(30);
        assert!(!valid_sfnt(&font), "table past the bytes");
        // A ttcf collection holding the minimal face behind its offset table.
        let mut ttc = Vec::new();
        ttc.extend_from_slice(b"ttcf");
        ttc.extend_from_slice(&0x0002_0000u32.to_be_bytes()); // version
        ttc.extend_from_slice(&1u32.to_be_bytes()); // numFonts
        ttc.extend_from_slice(&16u32.to_be_bytes()); // the face, behind this header
        ttc.extend_from_slice(&minimal_sfnt());
        assert!(valid_sfnt(&ttc), "ttcf with a valid face");
        let mut ttc = ttc.clone();
        ttc[12..16].copy_from_slice(&9999u32.to_be_bytes());
        assert!(!valid_sfnt(&ttc), "ttcf face offset past the bytes");
    }

    fn face(family: &str, srcs: &[&str]) -> FontFace {
        FontFace {
            family: family.to_string(),
            srcs: srcs.iter().map(|s| s.to_string()).collect(),
            weight: None,
            style: None,
            media: Vec::new(),
        }
    }

    #[test]
    fn a_loaded_face_claims_no_fallback_on_the_next_pass() {
        // The first src loads; the fallback was for that face only, so a later pass (a
        // resize re-registers) must not register it beside the src that loaded. It is
        // also never marked tried, which is what lets another face load it (next test).
        let a = face("A", &["good.woff", "backup.ttf"]);
        let (mut tried, mut loaded, mut done) = (
            std::collections::HashSet::new(),
            std::collections::HashSet::new(),
            std::collections::HashSet::new(),
        );
        assert_eq!(
            claim_font_src(&mut tried, &loaded, &done, &a),
            Some(FontClaim::Load("good.woff".to_string()))
        );
        loaded.insert("good.woff".to_string());
        finish_font_face(&mut done, &a);
        assert_eq!(
            claim_font_src(&mut tried, &loaded, &done, &a),
            None,
            "the fallback stays unregistered"
        );
        assert!(!tried.contains("backup.ttf"), "the fallback was never claimed");
    }

    #[test]
    fn a_failed_src_falls_through_once_and_is_never_retried() {
        let a = face("A", &["corrupt.ttf", "good.ttf"]);
        let (mut tried, mut loaded, mut done) = (
            std::collections::HashSet::new(),
            std::collections::HashSet::new(),
            std::collections::HashSet::new(),
        );
        assert_eq!(
            claim_font_src(&mut tried, &loaded, &done, &a),
            Some(FontClaim::Load("corrupt.ttf".to_string()))
        );
        // The corrupt src failed, so the next candidate is claimed in the same pass.
        assert_eq!(
            claim_font_src(&mut tried, &loaded, &done, &a),
            Some(FontClaim::Load("good.ttf".to_string()))
        );
        loaded.insert("good.ttf".to_string());
        finish_font_face(&mut done, &a);
        assert_eq!(claim_font_src(&mut tried, &loaded, &done, &a), None);
        // And no later face listing the corrupt src retries loading it (it never loaded,
        // so there is nothing to reuse either).
        let other = face("B", &["corrupt.ttf"]);
        assert_eq!(claim_font_src(&mut tried, &loaded, &done, &other), None);
    }

    #[test]
    fn a_src_shared_across_faces_loads_once_and_serves_each_face() {
        // Face A loads `main.woff`; its fallback `shared.ttf` is that face's alone, so a
        // different face listing `shared.ttf` (another family or weight sharing the file)
        // still loads it — marking it tried when A finished (the old behavior) blocked B.
        // A third face then reuses the registered bytes instead of registering them again.
        let a = face("A", &["main.woff", "shared.ttf"]);
        let b = face("B", &["shared.ttf"]);
        let c = face("C", &["shared.ttf"]);
        let (mut tried, mut loaded, mut done) = (
            std::collections::HashSet::new(),
            std::collections::HashSet::new(),
            std::collections::HashSet::new(),
        );
        assert_eq!(
            claim_font_src(&mut tried, &loaded, &done, &a),
            Some(FontClaim::Load("main.woff".to_string()))
        );
        loaded.insert("main.woff".to_string());
        finish_font_face(&mut done, &a);
        assert!(!tried.contains("shared.ttf"), "A finishing did not claim its fallback");

        assert_eq!(
            claim_font_src(&mut tried, &loaded, &done, &b),
            Some(FontClaim::Load("shared.ttf".to_string()))
        );
        loaded.insert("shared.ttf".to_string());
        finish_font_face(&mut done, &b);

        assert_eq!(
            claim_font_src(&mut tried, &loaded, &done, &c),
            Some(FontClaim::Reuse),
            "already registered: serves C without registering again"
        );
        finish_font_face(&mut done, &c);

        // Every finished face stays finished, and reuse claims nothing past the reused src.
        for f in [&a, &b, &c] {
            assert_eq!(claim_font_src(&mut tried, &loaded, &done, f), None);
        }
        let d = face("D", &["shared.ttf", "extra.ttf"]);
        assert_eq!(claim_font_src(&mut tried, &loaded, &done, &d), Some(FontClaim::Reuse));
        assert!(!tried.contains("extra.ttf"), "D's fallback was not claimed past the reuse");
    }

    #[test]
    fn woff1_inflates_to_sfnt_and_woff2_is_rejected() {
        use std::io::Write as _;
        // Two tables: one stored literally, one zlib-compressed, in a minimal WOFF1 container.
        let literal = b"head-table-bytes";
        let repeated = [b'A'; 200];
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&repeated).unwrap();
        let compressed = encoder.finish().unwrap();
        assert_ne!(compressed.len(), repeated.len());
        let flavor = 0x0001_0000u32;
        let directory = 44;
        let first_at = directory + 40;
        let second_at = first_at + literal.len();
        let mut woff = Vec::new();
        let header = |v: &mut Vec<u8>, bytes: &[u8]| v.extend_from_slice(bytes);
        header(&mut woff, b"wOFF");
        header(&mut woff, &flavor.to_be_bytes());
        header(&mut woff, &((second_at + compressed.len()) as u32).to_be_bytes());
        header(&mut woff, &2u16.to_be_bytes());
        header(&mut woff, &0u16.to_be_bytes());
        header(&mut woff, &0u32.to_be_bytes()); // totalSfntSize: unused by the decoder
        woff.resize(44, 0);
        let record = |woff: &mut Vec<u8>, tag: &[u8; 4], at: u32, comp: u32, orig: u32, sum: u32| {
            woff.extend_from_slice(tag);
            woff.extend_from_slice(&at.to_be_bytes());
            woff.extend_from_slice(&comp.to_be_bytes());
            woff.extend_from_slice(&orig.to_be_bytes());
            woff.extend_from_slice(&sum.to_be_bytes());
        };
        record(&mut woff, b"head", first_at as u32, literal.len() as u32, literal.len() as u32, 0x1111_1111);
        record(&mut woff, b"name", second_at as u32, compressed.len() as u32, repeated.len() as u32, 0x2222_2222);
        woff.extend_from_slice(literal);
        woff.extend_from_slice(&compressed);

        // Inflating fine is not enough: an unknown flavor inflates to bytes no font starts with.
        let mut corrupt = woff.clone();
        corrupt[4..8].copy_from_slice(b"XXXX");
        assert_eq!(sfnt_bytes(corrupt), None, "inflated bytes with an unknown flavor are no font");

        let sfnt = sfnt_bytes(woff).expect("woff1 inflates");
        let u32be = |at: usize| u32::from_be_bytes(sfnt[at..at + 4].try_into().unwrap());
        let u16be = |at: usize| u16::from_be_bytes(sfnt[at..at + 2].try_into().unwrap());
        assert_eq!(u32be(0), flavor);
        assert_eq!((u16be(4), u16be(6), u16be(8), u16be(10)), (2, 32, 1, 0));
        assert_eq!(&sfnt[12..16], b"head");
        assert_eq!(u32be(16), 0x1111_1111);
        assert_eq!(&sfnt[28..32], b"name");
        assert_eq!(u32be(32), 0x2222_2222);
        let (first, second) = (u32be(20) as usize, u32be(36) as usize);
        assert_eq!(&sfnt[first..first + literal.len()], literal);
        assert_eq!(&sfnt[second..second + repeated.len()], &repeated[..]);
        assert_eq!(u32be(24), literal.len() as u32);
        assert_eq!(u32be(40), repeated.len() as u32);

        assert_eq!(sfnt_bytes(b"wOF2garbage".to_vec()), None, "woff2 has no decoder");
        assert_eq!(sfnt_bytes(minimal_sfnt()), Some(minimal_sfnt()), "a plain font passes through");
        assert_eq!(sfnt_bytes(b"plain sfnt bytes".to_vec()), None, "bytes that are no font");
        assert_eq!(sfnt_bytes(b"wOFFtruncated".to_vec()), None);
    }
}
