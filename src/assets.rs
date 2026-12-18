//! The interface, baked into the binary.
//!
//! Every asset is served under a path that contains a hash of all of them, so
//! browsers may cache them forever and still never see a stale file.

use crate::http::Reply;
use crate::seal;

const JS: &str = "text/javascript; charset=utf-8";

const FILES: &[(&str, &str, &[u8])] = &[
    ("app.css", "text/css; charset=utf-8", include_bytes!("../assets/app.css")),
    ("ink.js", JS, include_bytes!("../assets/ink.js")),
    ("clock.js", JS, include_bytes!("../assets/clock.js")),
    ("home.js", JS, include_bytes!("../assets/home.js")),
    ("editor.js", JS, include_bytes!("../assets/editor.js")),
    ("pdf.min.mjs", JS, include_bytes!("../assets/pdf.min.mjs")),
    ("pdf.worker.min.mjs", JS, include_bytes!("../assets/pdf.worker.min.mjs")),
    ("icon.svg", "image/svg+xml", include_bytes!("../assets/icon.svg")),
];

pub struct Assets {
    /// Where the assets live, e.g. `/assets/3fa91c0b`.
    pub base: String,
    gzipped: Vec<Vec<u8>>,
}

impl Assets {
    pub fn load() -> Assets {
        let everything: Vec<u8> = FILES.iter().flat_map(|(_, _, bytes)| bytes.iter().copied()).collect();
        Assets {
            base: format!("/assets/{}", &seal::sha256(&everything)[..8]),
            gzipped: FILES.iter().map(|(_, _, bytes)| gzip(bytes)).collect(),
        }
    }

    pub fn serve(&self, name: &str, gzip: bool) -> Option<Reply> {
        let (index, &(_, kind, bytes)) = FILES.iter().enumerate().find(|(_, file)| file.0 == name)?;
        let reply = match gzip {
            true => Reply::new(200, kind, self.gzipped[index].clone()).header("Content-Encoding", "gzip"),
            false => Reply::new(200, kind, bytes),
        };
        Some(reply.header("Cache-Control", "public, max-age=31536000, immutable").header("Vary", "Accept-Encoding"))
    }
}

/// A gzip file is a deflate stream between a ten-byte header and a checksum.
fn gzip(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff];
    out.extend(miniz_oxide::deflate::compress_to_vec(data, 8));
    out.extend(crc32(data).to_le_bytes());
    out.extend((data.len() as u32).to_le_bytes());
    out
}

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0u32, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| if crc & 1 == 1 { crc >> 1 ^ 0xEDB8_8320 } else { crc >> 1 })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_matches_the_standard_check_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn gzip_wraps_a_deflate_stream() {
        let packed = gzip(b"hello hello hello hello");
        let inner = &packed[10..packed.len() - 8];
        assert_eq!(miniz_oxide::inflate::decompress_to_vec(inner).unwrap(), b"hello hello hello hello");
    }
}
