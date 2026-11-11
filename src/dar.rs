//! Reading a DAR: a plain zip file with a JAR-style manifest.

use anyhow::{bail, Context, Result};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum EntryKind {
    /// A compiled Daml-LF package (protobuf `daml_lf.Archive`).
    Dalf,
    /// Daml source code shipped alongside the compiled package.
    DamlSource,
    /// GHC interface files (`.hi`, `.hie`) used by the compiler for
    /// incremental builds and IDE support. Not used by the ledger.
    Interface,
    /// `META-INF/MANIFEST.MF`
    Manifest,
    Other,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Entry {
    pub name: String,
    pub size: u64,
    pub kind: EntryKind,
}

pub struct Dar {
    pub entries: Vec<Entry>,
    pub manifest: BTreeMap<String, String>,
    /// Raw bytes of every `.dalf`, keyed by path inside the zip.
    pub dalfs: BTreeMap<String, Vec<u8>>,
}

impl Dar {
    pub fn main_dalf(&self) -> Option<&str> {
        self.manifest.get("Main-Dalf").map(|s| s.as_str())
    }
}

fn classify(name: &str) -> EntryKind {
    if name.ends_with(".dalf") {
        EntryKind::Dalf
    } else if name.ends_with(".daml") {
        EntryKind::DamlSource
    } else if name.ends_with(".hi") || name.ends_with(".hie") {
        EntryKind::Interface
    } else if name == "META-INF/MANIFEST.MF" {
        EntryKind::Manifest
    } else {
        EntryKind::Other
    }
}

/// JAR manifests wrap long lines at 72 bytes; continuation lines start with
/// a single space.
pub fn parse_manifest(text: &str) -> BTreeMap<String, String> {
    let mut lines: Vec<String> = Vec::new();
    for raw in text.lines() {
        let raw = raw.trim_end_matches('\r');
        if let Some(cont) = raw.strip_prefix(' ') {
            if let Some(last) = lines.last_mut() {
                last.push_str(cont);
                continue;
            }
        }
        lines.push(raw.to_string());
    }
    lines
        .into_iter()
        .filter_map(|l| {
            let (k, v) = l.split_once(':')?;
            Some((k.trim().to_string(), v.trim().to_string()))
        })
        .collect()
}

pub fn read_dar(path: &Path) -> Result<Dar> {
    let file = std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut zip = zip::ZipArchive::new(file).context("DAR is not a valid zip archive")?;
    let mut entries = Vec::new();
    let mut manifest = BTreeMap::new();
    let mut dalfs = BTreeMap::new();
    for i in 0..zip.len() {
        let mut f = zip.by_index(i)?;
        if f.is_dir() {
            continue;
        }
        let name = f.name().to_string();
        let kind = classify(&name);
        entries.push(Entry {
            name: name.clone(),
            size: f.size(),
            kind,
        });
        match kind {
            EntryKind::Dalf => {
                let mut buf = Vec::with_capacity(f.size() as usize);
                f.read_to_end(&mut buf)?;
                dalfs.insert(name, buf);
            }
            EntryKind::Manifest => {
                let mut s = String::new();
                f.read_to_string(&mut s)?;
                manifest = parse_manifest(&s);
            }
            _ => {}
        }
    }
    if dalfs.is_empty() {
        bail!("no .dalf files found in {}", path.display());
    }
    Ok(Dar {
        entries,
        manifest,
        dalfs,
    })
}
