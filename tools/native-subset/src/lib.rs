//! Decides whether a native mod's owner update stays inside the subset that may merge without a
//! reviewer. It reads the whole new package and the previous one as data: nothing is extracted,
//! compiled or run. See README.md for the rules.

pub mod manifests;
pub mod package;
pub mod report;
pub mod source;

pub use report::{Finding, Report, Rule, Side};
use sha2::{Digest, Sha256};

/// One owner update: the registry entry's id and new version, both packages and their pinned
/// SHA-256s, and each `horizon` commit with an SDK release, with the horizon-mixins revision it
/// builds (`None` when that commit names none).
pub struct Update<'a> {
    pub id: &'a str,
    pub version: &'a str,
    pub old: &'a [u8],
    pub old_sha256: &'a str,
    pub new: &'a [u8],
    pub new_sha256: &'a str,
    pub pins: &'a [(String, Option<String>)],
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub fn check(update: &Update) -> Report {
    let mut report = Report::default();
    let mut hashed = true;
    for (side, bytes, want) in [
        (Side::Old, update.old, update.old_sha256),
        (Side::New, update.new, update.new_sha256),
    ] {
        if sha256_hex(bytes) != want {
            report.add(Rule::Hash, side, "", 0, "SHA-256 differs from the entry");
            hashed = false;
        }
    }
    // Only bytes the entry pins are read.
    if !hashed {
        return report;
    }
    let old = package::read(&mut report, Side::Old, update.old);
    let Some(new) = package::read(&mut report, Side::New, update.new) else {
        return report;
    };
    package::check_layout(&mut report, &new);
    if let Some(old) = &old {
        manifests::check(&mut report, old, &new, update);
    }
    source::check(&mut report, &new);
    report
}

#[cfg(test)]
pub(crate) mod testutil {
    //! Zips written byte by byte, so a test can make the ones no writer would: links, clashing
    //! names, lying headers.
    use std::io::{Cursor, Write};

    pub struct Entry {
        name: Vec<u8>,
        data: Vec<u8>,
        mode: u32,
        method: u16,
        size: Option<u64>,
        crc: Option<u32>,
        uncompressed: u64,
        real_crc: u32,
    }

    impl Entry {
        pub fn raw(name: Vec<u8>, data: &[u8], mode: u32) -> Entry {
            Entry {
                name,
                data: data.to_vec(),
                mode,
                method: 0,
                size: None,
                crc: None,
                uncompressed: data.len() as u64,
                real_crc: crc32(data),
            }
        }
        pub fn file(name: &str, data: &[u8]) -> Entry {
            Entry::raw(name.as_bytes().to_vec(), data, 0o100644)
        }
        pub fn mode(name: &str, data: &[u8], mode: u32) -> Entry {
            Entry::raw(name.as_bytes().to_vec(), data, mode)
        }
        pub fn sized(name: &str, data: &[u8], size: u64) -> Entry {
            Entry {
                size: Some(size),
                ..Entry::file(name, data)
            }
        }
        pub fn crc(name: &str, data: &[u8], crc: u32) -> Entry {
            Entry {
                crc: Some(crc),
                ..Entry::file(name, data)
            }
        }
        /// Deflated by the zip crate's writer, then copied out of its archive.
        pub fn deflated(name: &str, data: &[u8]) -> Entry {
            let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated)
                .large_file(true);
            w.start_file("x", options).unwrap();
            w.write_all(data).unwrap();
            let bytes = w.finish().unwrap().into_inner();
            let mut archive = zip::ZipArchive::new(Cursor::new(&bytes)).unwrap();
            let f = archive.by_index_raw(0).unwrap();
            let start = f.data_start().unwrap() as usize;
            let compressed = bytes[start..start + f.compressed_size() as usize].to_vec();
            Entry {
                name: name.as_bytes().to_vec(),
                data: compressed,
                mode: 0o100644,
                method: 8,
                size: None,
                crc: None,
                uncompressed: data.len() as u64,
                real_crc: crc32(data),
            }
        }
        pub fn claiming(self, size: u64) -> Entry {
            Entry {
                size: Some(size),
                ..self
            }
        }
    }

    pub fn crc32(data: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 == 1 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    /// A zip of `entries`, in order, each name as given, made on unix with its mode.
    pub fn zip(entries: &[Entry]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for e in entries {
            let offset = out.len() as u32;
            let size = e.size.unwrap_or(e.uncompressed).min(u64::from(u32::MAX)) as u32;
            let crc = e.crc.unwrap_or(e.real_crc);
            let common = |v: &mut Vec<u8>| {
                v.extend(0x0800u16.to_le_bytes()); // UTF-8 names
                v.extend(e.method.to_le_bytes());
                v.extend(0u16.to_le_bytes());
                v.extend(0x21u16.to_le_bytes());
                v.extend(crc.to_le_bytes());
                v.extend((e.data.len() as u32).to_le_bytes());
                v.extend(size.to_le_bytes());
                v.extend((e.name.len() as u16).to_le_bytes());
                v.extend(0u16.to_le_bytes());
            };
            out.extend(0x0403_4b50u32.to_le_bytes());
            out.extend(20u16.to_le_bytes());
            common(&mut out);
            out.extend(&e.name);
            out.extend(&e.data);
            central.extend(0x0201_4b50u32.to_le_bytes());
            central.extend((3u16 << 8 | 20).to_le_bytes());
            central.extend(20u16.to_le_bytes());
            common(&mut central);
            central.extend(0u16.to_le_bytes());
            central.extend(0u16.to_le_bytes());
            central.extend(0u16.to_le_bytes());
            central.extend((e.mode << 16).to_le_bytes());
            central.extend(offset.to_le_bytes());
            central.extend(&e.name);
        }
        let start = out.len() as u32;
        out.extend(&central);
        out.extend(0x0605_4b50u32.to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out.extend((entries.len() as u16).to_le_bytes());
        out.extend((entries.len() as u16).to_le_bytes());
        out.extend((central.len() as u32).to_le_bytes());
        out.extend(start.to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out
    }
}
