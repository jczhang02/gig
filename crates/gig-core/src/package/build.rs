//! Build a package: optional manifest from the directory, then a deterministic zip.

use crate::models::PackageKind;
use crate::package::manifest::Manifest;
use crate::package::validate::{self, Checked};
use crate::package::{rules, Layout};
use crate::{Error, Result};
use std::collections::BTreeSet;
use std::fs;
use std::io::{Read, Write};
use std::path::Path;
use zip::write::FileOptions;

/// `write_manifest`: derive the allowlist from the package directory (refusing on
/// the first unsafe entry). Then write the zip and run the full check.
pub fn build(
    dev_path: &Path,
    package_id: &str,
    kind: PackageKind,
    write_manifest: bool,
    client_named: &[String],
) -> Result<Checked> {
    rules::validate_package_id(package_id)?;
    let layout = Layout::new(dev_path, package_id);
    if !layout.package_dir.is_dir() {
        return Err(Error::NotFound(format!(
            "package directory {}",
            layout.package_dir.display()
        )));
    }
    if write_manifest {
        let mut files = BTreeSet::new();
        validate::walk(&layout.package_dir, &layout.package_dir, &mut files)?;
        if files.is_empty() {
            return Err(Error::UnsafePackage("package directory is empty".into()));
        }
        let manifest = Manifest {
            version: 1,
            package_id: package_id.to_string(),
            kind,
            files: files.into_iter().collect(),
            client_named: client_named.to_vec(),
        };
        manifest.validate(package_id)?;
        manifest.write(&layout.manifest_path)?;
    }
    let manifest = Manifest::read(&layout.manifest_path)?;
    manifest.validate(package_id)?;
    write_zip(&layout, &manifest)?;
    validate::check(dev_path, package_id)
}

fn write_zip(layout: &Layout, manifest: &Manifest) -> Result<()> {
    let tmp = layout
        .delivery_dir
        .join(format!("{}.zip.tmp", manifest.package_id));
    let file = fs::File::create(&tmp).map_err(|e| Error::PathUnavailable(tmp.clone(), e))?;
    let mut zip = zip::ZipWriter::new(file);
    let options = FileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .unix_permissions(0o644)
        // Day 2 keeps a UTC+8 conversion from underflowing 1980.
        .last_modified_time(zip::DateTime::from_date_and_time(1980, 1, 2, 0, 0, 0).expect("valid DOS date"));
    let mut files = manifest.files.clone();
    files.sort();
    let mut buf = Vec::new();
    for name in &files {
        let src = layout.package_dir.join(name);
        let mut f = fs::File::open(&src).map_err(|e| Error::PathUnavailable(src.clone(), e))?;
        buf.clear();
        f.read_to_end(&mut buf)?;
        zip.start_file(name, options)
            .map_err(|e| Error::Io(std::io::Error::other(e)))?;
        zip.write_all(&buf)?;
    }
    zip.finish()
        .map_err(|e| Error::Io(std::io::Error::other(e)))?;
    fs::rename(&tmp, &layout.zip_path)
        .map_err(|e| Error::PathUnavailable(layout.zip_path.clone(), e))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zip_is_deterministic() {
        let dir = tempfile::tempdir().unwrap();
        let dev = dir.path().join("p");
        fs::create_dir_all(dev.join("delivery/x-v1/sub")).unwrap();
        fs::write(dev.join("delivery/x-v1/a.txt"), "a").unwrap();
        fs::write(dev.join("delivery/x-v1/sub/b.txt"), "b").unwrap();
        let first = build(&dev, "x-v1", PackageKind::Full, true, &[]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        fs::write(dev.join("delivery/x-v1/a.txt"), "a").unwrap();
        let second = build(&dev, "x-v1", PackageKind::Full, true, &[]).unwrap();
        assert_eq!(first.zip_sha256, second.zip_sha256);
        assert_eq!(first.files, vec!["a.txt", "sub/b.txt"]);
    }

    struct Bits<'a> {
        data: &'a [u8],
        pos: usize,
    }

    impl Bits<'_> {
        fn take(&mut self, n: usize) -> usize {
            let mut v = 0;
            for i in 0..n {
                let bit = (self.data[self.pos / 8] >> (self.pos % 8)) & 1;
                v |= (bit as usize) << i;
                self.pos += 1;
            }
            v
        }
    }

    // Windows Explorer (zipfldr.dll) rejects dynamic blocks with no distance code.
    fn first_block_has_distance_code(deflate: &[u8]) -> bool {
        let mut b = Bits { data: deflate, pos: 0 };
        b.take(1);
        match b.take(2) {
            0 | 1 => return true,
            2 => {}
            t => panic!("invalid BTYPE {t}"),
        }
        let hlit = b.take(5) + 257;
        let hdist = b.take(5) + 1;
        let hclen = b.take(4) + 4;
        const ORDER: [usize; 19] = [
            16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
        ];
        let mut cl = [0usize; 19];
        for &o in ORDER.iter().take(hclen) {
            cl[o] = b.take(3);
        }
        // Canonical Huffman decode of the code-length alphabet.
        let mut count = [0usize; 8];
        for &l in &cl {
            count[l] += 1;
        }
        count[0] = 0;
        let mut first = [0usize; 8];
        let mut code = 0;
        for l in 1..8 {
            code = (code + count[l - 1]) << 1;
            first[l] = code;
        }
        let mut symbols: Vec<Vec<usize>> = vec![Vec::new(); 8];
        for (sym, &l) in cl.iter().enumerate() {
            symbols[l].push(sym);
        }
        let decode = |b: &mut Bits| -> usize {
            let mut code = 0;
            for l in 1..8 {
                code = (code << 1) | b.take(1);
                if code >= first[l] && code - first[l] < symbols[l].len() && l > 0 {
                    return symbols[l][code - first[l]];
                }
            }
            panic!("bad code-length code");
        };
        let mut lens: Vec<usize> = Vec::new();
        while lens.len() < hlit + hdist {
            match decode(&mut b) {
                s @ 0..=15 => lens.push(s),
                16 => {
                    let prev = *lens.last().unwrap();
                    let n = 3 + b.take(2);
                    lens.extend(std::iter::repeat_n(prev, n));
                }
                17 => {
                    let n = 3 + b.take(3);
                    lens.extend(std::iter::repeat_n(0, n));
                }
                _ => {
                    let n = 11 + b.take(7);
                    lens.extend(std::iter::repeat_n(0, n));
                }
            }
        }
        lens[hlit..hlit + hdist].iter().any(|&l| l != 0)
    }

    #[test]
    fn zip_blocks_and_dates_are_windows_explorer_safe() {
        let dir = tempfile::tempdir().unwrap();
        let dev = dir.path().join("p");
        fs::create_dir_all(dev.join("delivery/x-v1")).unwrap();
        let mut state = 0x2545_f491_4f6c_dd1du64;
        for n in 0..8 {
            let content: Vec<u8> = (0..200 + n * 53)
                .map(|_| {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    32 + (state >> 33) as u8 % 95
                })
                .collect();
            fs::write(dev.join(format!("delivery/x-v1/f{n}.txt")), content).unwrap();
        }
        build(&dev, "x-v1", PackageKind::Full, true, &[]).unwrap();
        let zip = fs::read(Layout::new(&dev, "x-v1").zip_path).unwrap();
        let u16at = |o: usize| u16::from_le_bytes([zip[o], zip[o + 1]]) as usize;
        let u32at = |o: usize| u32::from_le_bytes(zip[o..o + 4].try_into().unwrap()) as usize;
        let mut off = 0;
        let mut entries = 0;
        while zip[off..off + 4] == [0x50, 0x4b, 3, 4] {
            let (method, date) = (u16at(off + 8), u16at(off + 12));
            let (csize, name, extra) = (u32at(off + 18), u16at(off + 26), u16at(off + 28));
            let start = off + 30 + name + extra;
            let year = 1980 + (date >> 9);
            let (month, day) = ((date >> 5) & 0xf, date & 0x1f);
            assert!((year, month, day) >= (1980, 1, 2), "DOS date {year}-{month}-{day}");
            if method == 8 {
                assert!(
                    first_block_has_distance_code(&zip[start..start + csize]),
                    "entry {entries} starts with a dynamic block without distance codes"
                );
            }
            entries += 1;
            off = start + csize;
        }
        assert_eq!(entries, 8);
    }
}
