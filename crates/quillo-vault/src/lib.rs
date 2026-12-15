//! Public stub for Quillo's paid package vault (`crates/quillo-vault`).
//!
//! Public and contributor builds link this stub (`is_official() == false`).
//! Public package headers in `.qwep` files remain readable so `quillo check` and `quillo lsp`
//! work without a license, while unlocking, decrypting, or packing paid packages requires an
//! official Quillo build linked against the private `quillo-vault` crate.

use serde::{Deserialize, Serialize};
use std::fmt;

pub const MAGIC: &[u8; 8] = b"QWEP\x01\x00\x00\x00";
pub const DEFAULT_GRACE_SECS: u64 = 7 * 24 * 3600;

/// The build's secret, as the private crate has it: neither `Clone` nor printable, so that
/// code written against this stub does not copy or print what an official build holds
/// (FEEDBACK121.md, Q-1957; branch feedback123-130). Its `Debug` says its version only.
pub struct BuildSecret {
    pub version: u32,
    pub share_a: [u8; 32],
    pub share_b: [u8; 32],
}

impl fmt::Debug for BuildSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "BuildSecret {{ version: {}, .. }}", self.version)
    }
}

impl BuildSecret {
    /// As the private crate's: there it fails where the system gives no random bytes.
    pub fn from_raw(version: u32, raw: &[u8; 32]) -> Result<Self, VaultError> {
        Ok(Self { version, share_a: *raw, share_b: [0u8; 32] })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExportSchema {
    pub name: String,
    pub params: Vec<(String, String)>,
    pub ret: String,
    pub fails: bool,
    pub effects: Option<u32>,
    pub line: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ComponentSchema {
    pub name: String,
    pub kind: String,
    pub params: Vec<(String, String)>,
    pub ret: Option<String>,
    pub effects: Option<u32>,
    pub line: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PublicHeader {
    pub format: u32,
    pub secret_version: u32,
    pub vendor: String,
    pub product: String,
    pub kind: String,
    pub version: String,
    pub summary: String,
    pub effects: Option<u32>,
    pub exports: Vec<ExportSchema>,
    pub components: Vec<ComponentSchema>,
    pub sealed_build_nonce: String,
    pub sealed_build: String,
    pub payload_nonce: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct VendorEntry {
    pub name: String,
    pub title: String,
    pub website: String,
    pub endpoint: String,
    pub public_key: String,
    pub status: String,
    #[serde(default)]
    pub catalog: Option<String>,
    #[serde(default)]
    pub on_refusal: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CatalogPayload {
    pub format: u32,
    pub issued: u64,
    pub vendors: Vec<VendorEntry>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SignedCatalog {
    pub format: u32,
    pub issued: u64,
    pub vendors: Vec<VendorEntry>,
    pub signature: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct LeaseLimits {
    #[serde(default)]
    pub seats: Option<u32>,
    #[serde(default)]
    pub tier: Option<String>,
    #[serde(default)]
    pub max_pages: Option<u32>,
    #[serde(default)]
    pub max_components: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LeasePayload {
    pub format: u32,
    pub lease_id: String,
    pub license_hash: String,
    pub vendor: String,
    pub product: String,
    pub kind: String,
    pub version_range: String,
    pub limits: LeaseLimits,
    pub machine: String,
    pub issued: u64,
    pub expires: u64,
    pub grace_secs: u64,
    pub on_refusal: String,
    pub key_share: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SignedLease {
    pub format: u32,
    pub lease_id: String,
    pub license_hash: String,
    pub vendor: String,
    pub product: String,
    pub kind: String,
    pub version_range: String,
    pub limits: LeaseLimits,
    pub machine: String,
    pub issued: u64,
    pub expires: u64,
    pub grace_secs: u64,
    pub on_refusal: String,
    pub key_share: String,
    pub signature: String,
}

impl SignedLease {
    pub fn payload(&self) -> LeasePayload {
        LeasePayload {
            format: self.format,
            lease_id: self.lease_id.clone(),
            license_hash: self.license_hash.clone(),
            vendor: self.vendor.clone(),
            product: self.product.clone(),
            kind: self.kind.clone(),
            version_range: self.version_range.clone(),
            limits: self.limits.clone(),
            machine: self.machine.clone(),
            issued: self.issued,
            expires: self.expires,
            grace_secs: self.grace_secs,
            on_refusal: self.on_refusal.clone(),
            key_share: self.key_share.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefusalAction {
    Unload,
    Stop,
}

impl RefusalAction {
    pub fn from_str(s: &str) -> Self {
        if s.eq_ignore_ascii_case("stop") {
            Self::Stop
        } else {
            Self::Unload
        }
    }
}

#[derive(Clone, Debug)]
pub struct UnlockInfo {
    pub vendor: String,
    pub product: String,
    pub kind: String,
    pub version: String,
    pub lease_id: String,
    pub expires: u64,
    pub grace_secs: u64,
    pub in_grace: bool,
    pub on_refusal: RefusalAction,
    pub limits: LeaseLimits,
}

#[derive(Debug)]
pub struct UnlockResult<T> {
    pub header: PublicHeader,
    pub info: UnlockInfo,
    pub value: T,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VaultError {
    StubBuild(String),
    NewerQuilloNeeded(String),
    LicenseRefused(String),
    LicenseExpired(String),
    Tampered(String),
    Message(String),
}

impl fmt::Display for VaultError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VaultError::StubBuild(s)
            | VaultError::NewerQuilloNeeded(s)
            | VaultError::LicenseRefused(s)
            | VaultError::LicenseExpired(s)
            | VaultError::Tampered(s)
            | VaultError::Message(s) => f.write_str(s),
        }
    }
}

impl std::error::Error for VaultError {}

pub fn is_official() -> bool {
    false
}

/// Reads the unauthenticated public header of a `.qwep` package (used by `quillo check` and LSP).
pub fn read_header(bytes: &[u8]) -> Result<PublicHeader, String> {
    if bytes.len() < 12 || &bytes[..8] != MAGIC {
        return Err("not a valid .qwep package".into());
    }
    let hlen = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    // Check with checked_sub so a large u32 header length cannot wrap `12 + hlen` on 32-bit targets (FEEDBACK104, Q-1569).
    if hlen == 0 || bytes.len().checked_sub(12).is_none_or(|rest| rest < hlen) {
        return Err("truncated .qwep header".into());
    }
    let header: PublicHeader = serde_json::from_slice(&bytes[12..12 + hlen])
        .map_err(|e| format!("corrupt .qwep header: {}", e))?;
    if header.format != 1 {
        return Err(format!("unsupported .qwep format {}", header.format));
    }
    Ok(header)
}

pub fn machine_id() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

/// The private crate reads semver's ranges; here, where no package opens, only `*` and the
/// version itself. An empty range covers nothing, there and here (FEEDBACK121.md, Q-1956).
pub fn version_matches(version: &str, range: &str) -> bool {
    let range = range.trim();
    range == "*" || (!range.is_empty() && range == version)
}

pub fn verify_catalog(_catalog_json: &str) -> Result<SignedCatalog, VaultError> {
    Err(VaultError::StubBuild("paid package verification requires an official Quillo build".into()))
}

pub fn verify_lease(
    _lease_json: &str,
    _catalog: &SignedCatalog,
    expected_vendor: &str,
    expected_product: &str,
    _expected_version: &str,
    _expected_kind: &str,
    _machine: &str,
    _now: u64,
    _allow_grace: bool,
) -> Result<(SignedLease, RefusalAction, bool), VaultError> {
    Err(VaultError::StubBuild(format!(
        "{}/{}: this package needs an official Quillo build",
        expected_vendor, expected_product
    )))
}

pub fn unlock_and_parse<T>(
    bytes: &[u8],
    _lease_json: &str,
    _catalog_json: &str,
    _secret: &BuildSecret,
    _now: u64,
    _allow_grace: bool,
    _parser: impl FnOnce(&PublicHeader, &LeaseLimits, &str) -> Result<T, String>,
) -> Result<UnlockResult<T>, VaultError> {
    let label = read_header(bytes)
        .map(|h| format!("{}/{}", h.vendor, h.product))
        .unwrap_or_else(|_| "paid package".into());
    Err(VaultError::StubBuild(format!("{}: this package needs an official Quillo build", label)))
}

pub fn pack_package(
    header: &mut PublicHeader,
    _source: &str,
    _secret: &BuildSecret,
    _r_vendor_out: &mut [u8; 32],
) -> Result<Vec<u8>, VaultError> {
    Err(VaultError::StubBuild(format!(
        "{}/{}: packing paid .qwep packages requires an official Quillo build",
        header.vendor, header.product
    )))
}
