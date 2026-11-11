//! Decoding a `.dalf`: `Archive` -> `ArchivePayload` -> `daml_lf_2.Package`.
//!
//! The layering is
//!
//! ```text
//! .dalf bytes = protobuf daml_lf.Archive {
//!     hash_function = SHA256
//!     hash          = hex(sha256(payload))      <- this IS the package id
//!     payload       = protobuf daml_lf.ArchivePayload {
//!         minor     = "1" | "2" | "dev" ...       (LF minor version)
//!         daml_lf_2 = protobuf daml_lf_2.Package  (the actual program)
//!     }
//! }
//! ```

use crate::proto::daml_lf::{archive_payload, Archive, ArchivePayload};
use crate::proto::daml_lf_2 as lf;
use anyhow::{bail, Context, Result};
use prost::Message;
use sha2::{Digest, Sha256};

pub struct LoadedPackage {
    /// Path of the dalf inside the DAR (or on disk).
    pub source: String,
    /// Package id as stated in the archive.
    pub id: String,
    /// sha256 of the payload, recomputed by us.
    pub computed_hash: String,
    pub lf_major: u32,
    pub lf_minor: String,
    pub dalf_size: usize,
    pub payload_size: usize,
    pub payload: ArchivePayload,
    pub pkg: lf::Package,
}

impl LoadedPackage {
    pub fn hash_ok(&self) -> bool {
        self.id == self.computed_hash
    }
    pub fn lf_version(&self) -> String {
        format!("{}.{}", self.lf_major, self.lf_minor)
    }
    pub fn name(&self) -> String {
        self.pkg
            .metadata
            .as_ref()
            .map(|m| self.s(m.name_interned_str).to_string())
            .unwrap_or_else(|| "<no metadata>".into())
    }
    pub fn version(&self) -> String {
        self.pkg
            .metadata
            .as_ref()
            .map(|m| self.s(m.version_interned_str).to_string())
            .unwrap_or_default()
    }
    pub fn upgrades(&self) -> Option<String> {
        let m = self.pkg.metadata.as_ref()?;
        let u = m.upgraded_package_id.as_ref()?;
        Some(self.s(u.upgraded_package_id_interned_str).to_string())
    }
}

pub fn decode_archive(bytes: &[u8]) -> Result<Archive> {
    Archive::decode(bytes).context("cannot decode daml_lf.Archive")
}

pub fn load_dalf(source: &str, bytes: &[u8]) -> Result<LoadedPackage> {
    let archive = decode_archive(bytes)?;
    let computed_hash = hex::encode(Sha256::digest(&archive.payload));
    let payload = ArchivePayload::decode(archive.payload.as_slice())
        .context("cannot decode daml_lf.ArchivePayload")?;
    let (lf_major, pkg) = match &payload.sum {
        Some(archive_payload::Sum::DamlLf2(b)) => (
            2,
            lf::Package::decode(b.as_slice()).context("cannot decode daml_lf_2.Package")?,
        ),
        Some(archive_payload::Sum::DamlLf1(_)) => {
            bail!("{source}: Daml-LF 1 package (Daml 2.x SDK); this tool only decodes Daml-LF 2")
        }
        None => bail!("{source}: archive payload has no package"),
    };
    Ok(LoadedPackage {
        source: source.to_string(),
        id: archive.hash.clone(),
        computed_hash,
        lf_major,
        lf_minor: payload.minor.clone(),
        dalf_size: bytes.len(),
        payload_size: archive.payload.len(),
        payload,
        pkg,
    })
}
