//! Official CDN / update-server resource planner & verifier driven by the game's
//! `addressconfig.txt`, `version.txt`, `FileList.txt`, and `cfg.ResDivideCfg.oc`.
//!
//! Uses only standard public HTTP/1.1 CDN endpoints declared in `addressconfig.txt`
//! (e.g. `AndroidResAddr` / `AndroidFileListAddr`) and detects internal RFC1918 LAN
//! addresses such as `UpdServerAddress = 10.0.12.84:6666`.

use crate::{ExportError, ExportResult};
use devx_scripts::il2cpp::Il2CppDumpReport;
use devx_scripts::oc::{OcDecodeOptions, OcFileInput, decode_oc_batch};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::{BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use zip::ZipArchive;

/// Selection mode for deciding which CDN bundles to list or download.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum CdnDownloadMode {
    /// Only bundles missing from the local APK that belong to the APK's own version
    /// (`assets/version/FileList.txt` base files + `cfg.ResDivideCfg.oc` / vehicle `.oc` DLC).
    #[default]
    OurVersionMissing,
    /// Every bundle on the live CDN `FileList.txt` missing from the local APK/workspace.
    AllMissing,
    /// Every bundle listed in the live CDN `FileList.txt` regardless of local presence.
    Full,
}

impl CdnDownloadMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OurVersionMissing => "our-version",
            Self::AllMissing => "all-missing",
            Self::Full => "full",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "our-version" | "our" | "version" | "dlc" => Ok(Self::OurVersionMissing),
            "all-missing" | "missing" => Ok(Self::AllMissing),
            "full" | "all" => Ok(Self::Full),
            other => Err(format!(
                "invalid --mode `{other}` (expected our-version, all-missing, or full)"
            )),
        }
    }
}

/// Parsed entries from the game's `addressconfig.txt`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AddressConfig {
    pub entries: BTreeMap<String, String>,
    pub android_version_addr: Option<String>,
    pub android_res_addr: Option<String>,
    pub android_file_list_addr: Option<String>,
    pub pc_res_addr: Option<String>,
    pub iphone_res_addr: Option<String>,
    pub upd_server_address: Option<String>,
    pub upd_server_is_private_lan: bool,
}

/// Version metadata parsed from `version/version.txt`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VersionInfo {
    #[serde(default, alias = "strV")]
    pub str_v: String,
    #[serde(default)]
    pub code: String,
    #[serde(default, alias = "codeVersion")]
    pub code_version: String,
    #[serde(default, alias = "baseVersion")]
    pub base_version: String,
    #[serde(default, alias = "pkgVersion")]
    pub pkg_version: String,
}

/// Single bundle entry from `version/FileList.txt`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResFileEntry {
    pub path: String,
    #[serde(default)]
    pub md5: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default, alias = "packegeType", alias = "packageType")]
    pub packege_type: i32,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct ResFileListJson {
    #[serde(default)]
    files: Vec<ResFileEntry>,
}

/// Options controlling CDN manifest inspection and parallel bundle downloads.
#[derive(Debug, Clone)]
pub struct CdnDownloadOptions {
    pub mode: CdnDownloadMode,
    pub filters: Vec<String>,
    pub vehicles_only: bool,
    pub pkg_type: Option<i32>,
    pub jobs: usize,
    pub limit: Option<usize>,
    pub address_config_override: Option<PathBuf>,
}

impl Default for CdnDownloadOptions {
    fn default() -> Self {
        Self {
            mode: CdnDownloadMode::OurVersionMissing,
            filters: Vec::new(),
            vehicles_only: false,
            pkg_type: None,
            jobs: 4,
            limit: None,
            address_config_override: None,
        }
    }
}

/// Planned bundle item ready to download or list.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CdnPlannedFile {
    pub entry: ResFileEntry,
    pub url: String,
    pub from_apk_filelist: bool,
    pub in_apk_res_divide: bool,
}

/// Full plan resolved from the APK/workspace and the live official HTTP CDN.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CdnDownloadPlan {
    pub address_config: AddressConfig,
    pub local_version: Option<VersionInfo>,
    pub server_version: Option<VersionInfo>,
    pub res_base_url: String,
    pub filelist_url: String,
    pub local_asset_count: usize,
    pub local_filelist_count: usize,
    pub server_filelist_count: usize,
    pub version_dlc_path_count: usize,
    pub items: Vec<CdnPlannedFile>,
    pub category_counts: BTreeMap<String, (usize, u64)>,
    pub total_bytes: u64,
}

/// Live progress update emitted while downloading CDN bundles.
#[derive(Debug, Clone)]
pub struct CdnProgressEvent {
    pub completed: usize,
    pub total: usize,
    pub path: String,
    pub bytes: u64,
    pub cached: bool,
}

/// Final summary returned after a CDN download run completes.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CdnDownloadReport {
    pub output_dir: PathBuf,
    pub downloaded: usize,
    pub skipped_existing: usize,
    pub failed: usize,
    pub bytes_downloaded: u64,
    pub bytes_total_planned: u64,
    pub errors: Vec<String>,
    pub downloaded_files: Vec<String>,
}

/// Parses `key = value` pairs from `addressconfig.txt` and classifies `UpdServerAddress`.
pub fn parse_address_config(raw: &str) -> AddressConfig {
    let text = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let mut cfg = AddressConfig::default();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
            continue;
        }
        let Some((k, v)) = trimmed.split_once('=') else {
            continue;
        };
        let key = k.trim().to_owned();
        let val = v.trim().to_owned();
        cfg.entries.insert(key.clone(), val.clone());
        match key.as_str() {
            "AndroidVersionAddr" => cfg.android_version_addr = Some(val),
            "AndroidResAddr" => cfg.android_res_addr = Some(val),
            "AndroidFileListAddr" => cfg.android_file_list_addr = Some(val),
            "PcResAddr" => cfg.pc_res_addr = Some(val),
            "iPhoneResAddr" => cfg.iphone_res_addr = Some(val),
            "UpdServerAddress" => {
                cfg.upd_server_is_private_lan = is_private_lan_endpoint(&val);
                cfg.upd_server_address = Some(val);
            }
            _ => {}
        }
    }
    cfg
}

fn is_private_lan_endpoint(endpoint: &str) -> bool {
    let host = endpoint
        .trim()
        .strip_prefix("http://")
        .or_else(|| endpoint.trim().strip_prefix("https://"))
        .unwrap_or(endpoint.trim());
    let host = host.split('/').next().unwrap_or(host);
    let host = host.split(':').next().unwrap_or(host);
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        return ip.is_private() || ip.is_loopback() || ip.is_link_local();
    }
    false
}

/// Constructs the exact CDN URL used by IL2CPP `UpdateMgr.<_Download>d__138`.
pub fn build_cdn_file_url(base_res_addr: &str, entry: &ResFileEntry) -> String {
    let base = if base_res_addr.ends_with('/') {
        base_res_addr.to_owned()
    } else {
        format!("{base_res_addr}/")
    };
    let clean_path = entry.path.trim_start_matches('/');
    let encoded_path = if let Some(slash_idx) = clean_path.find('/') {
        let (dir_with_slash, file_part) = clean_path.split_at(slash_idx + 1);
        format!("{dir_with_slash}{}", escape_url_segment(file_part))
    } else {
        escape_url_segment(clean_path)
    };
    if entry.md5.is_empty() {
        format!("{base}{encoded_path}")
    } else {
        format!("{base}{encoded_path}?v={}", entry.md5.trim())
    }
}

fn escape_url_segment(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'/') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(hex_upper(b >> 4));
            out.push(hex_upper(b & 0x0f));
        }
    }
    out
}

fn hex_upper(n: u8) -> char {
    match n {
        0..=9 => (b'0' + n) as char,
        10..=15 => (b'A' + (n - 10)) as char,
        _ => '0',
    }
}

/// Computes lowercase RFC 1321 MD5 digest hex string in pure Rust.
pub fn md5_hex(data: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_le_bytes());

    let mut a0: u32 = 0x67452301;
    let mut b0: u32 = 0xefcdab89;
    let mut c0: u32 = 0x98badcfe;
    let mut d0: u32 = 0x10325476;

    for chunk in padded.as_chunks::<64>().0 {
        let mut m = [0u32; 16];
        for (i, w) in m.iter_mut().enumerate() {
            let b = i * 4;
            *w = u32::from_le_bytes([chunk[b], chunk[b + 1], chunk[b + 2], chunk[b + 3]]);
        }
        let mut a = a0;
        let mut b = b0;
        let mut c = c0;
        let mut d = d0;
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let temp = d;
            d = c;
            c = b;
            let sum = a.wrapping_add(f).wrapping_add(K[i]).wrapping_add(m[g]);
            b = b.wrapping_add(sum.rotate_left(S[i]));
            a = temp;
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }

    let mut out = String::with_capacity(32);
    for word in [a0, b0, c0, d0] {
        for b in word.to_le_bytes() {
            out.push(char::from_digit((b >> 4) as u32, 16).unwrap_or('0'));
            out.push(char::from_digit((b & 0x0f) as u32, 16).unwrap_or('0'));
        }
    }
    out
}

/// Checks whether a bundle path looks like a vehicle model, skin, or vehicle effect.
pub fn is_vehicle_bundle_path(path: &str) -> bool {
    let low = path.to_ascii_lowercase();
    low.starts_with("assembledvehicle/")
        || [
            "car_",
            "plane_",
            "moto_",
            "ship_",
            "boat_",
            "tanke",
            "tank_",
            "zaiju",
            "huracan",
            "kuanglong",
            "legao",
            "wuzhuang",
            "yacht",
            "ting_",
        ]
        .iter()
        .any(|kw| low.contains(kw))
}

fn matches_filters(path: &str, filters: &[String]) -> bool {
    if filters.is_empty() {
        return true;
    }
    let low = path.to_ascii_lowercase();
    filters
        .iter()
        .flat_map(|f| f.split('|'))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .any(|needle| low.contains(&needle.to_ascii_lowercase()))
}

struct LocalArchiveMetadata {
    address_config: AddressConfig,
    local_version: Option<VersionInfo>,
    local_filelist: Vec<ResFileEntry>,
    local_assets: HashSet<String>,
    version_dlc_paths: HashSet<String>,
}

fn read_zip_entry(zip: &mut ZipArchive<BufReader<File>>, candidates: &[&str]) -> Option<Vec<u8>> {
    for &name in candidates {
        if let Ok(mut entry) = zip.by_name(name) {
            let mut buf = Vec::with_capacity(entry.size() as usize);
            if entry.read_to_end(&mut buf).is_ok() {
                return Some(buf);
            }
        }
    }
    None
}

fn inspect_local_source(
    input: &Path,
    address_override: Option<&Path>,
) -> ExportResult<LocalArchiveMetadata> {
    let mut address_raw: Option<String> = address_override
        .and_then(|p| std::fs::read_to_string(p).ok());
    let mut version_raw: Option<String> = None;
    let mut filelist_raw: Option<String> = None;
    let mut local_assets = HashSet::new();
    let mut il2cpp_bin: Option<(String, Vec<u8>)> = None;
    let mut il2cpp_meta: Option<(String, Vec<u8>)> = None;
    let mut cfg_ocs: Vec<(String, Vec<u8>)> = Vec::new();

    if input.is_file() {
        let file = File::open(input)?;
        let mut zip = ZipArchive::new(BufReader::new(file))
            .map_err(|e| ExportError::Pack(format!("failed to open archive `{}`: {e}", input.display())))?;

        for i in 0..zip.len() {
            if let Ok(f) = zip.by_index(i)
                && let Ok(name_cow) = f.name()
                && let Some(rel) = name_cow.strip_prefix("assets/")
                && rel.ends_with(".ab")
            {
                local_assets.insert(rel.to_owned());
            }
        }

        if address_raw.is_none() {
            address_raw = read_zip_entry(
                &mut zip,
                &[
                    "assets/gameconfig/addressconfig.txt",
                    "assets/config/addressconfig.txt",
                    "addressconfig.txt",
                ],
            )
            .map(|b| String::from_utf8_lossy(&b).into_owned());
        }
        version_raw = read_zip_entry(
            &mut zip,
            &["assets/version/version.txt", "version/version.txt", "version.txt"],
        )
        .map(|b| String::from_utf8_lossy(&b).into_owned());
        filelist_raw = read_zip_entry(
            &mut zip,
            &[
                "assets/version/FileList.txt",
                "version/FileList.txt",
                "FileList.txt",
            ],
        )
        .map(|b| String::from_utf8_lossy(&b).into_owned());

        for bin_cand in [
            "lib/arm64-v8a/libil2cpp.so",
            "lib/armeabi-v7a/libil2cpp.so",
            "lib/x86_64/libil2cpp.so",
        ] {
            if let Some(bytes) = read_zip_entry(&mut zip, &[bin_cand]) {
                il2cpp_bin = Some((bin_cand.to_owned(), bytes));
                break;
            }
        }
        if let Some(bytes) = read_zip_entry(
            &mut zip,
            &[
                "assets/bin/Data/Managed/Metadata/global-metadata.dat",
                "Data/Managed/Metadata/global-metadata.dat",
            ],
        ) {
            il2cpp_meta = Some(("global-metadata.dat".to_owned(), bytes));
        }

        for oc_path in [
            "assets/cfg/cfg.ResDivideCfg.oc",
            "assets/cfg/cfg.VehicleCfg.oc",
            "assets/cfg/cfg.VehicleSkinCfg.oc",
            "assets/cfg/cfg.PlaneCfg.oc",
        ] {
            if let Some(bytes) = read_zip_entry(&mut zip, &[oc_path]) {
                cfg_ocs.push((oc_path.to_owned(), bytes));
            }
        }
    } else if input.is_dir() {
        let mut stack = vec![input.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in rd.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.is_file() {
                    let rel = p
                        .strip_prefix(input)
                        .unwrap_or(&p)
                        .to_string_lossy()
                        .replace('\\', "/");
                    let rel_clean = rel.strip_prefix("assets/").unwrap_or(&rel);
                    if rel_clean.ends_with(".ab") {
                        local_assets.insert(rel_clean.to_owned());
                    } else if address_raw.is_none() && rel_clean.ends_with("addressconfig.txt") {
                        address_raw = std::fs::read_to_string(&p).ok();
                    } else if version_raw.is_none() && rel_clean.ends_with("version/version.txt") {
                        version_raw = std::fs::read_to_string(&p).ok();
                    } else if filelist_raw.is_none() && rel_clean.ends_with("FileList.txt") {
                        filelist_raw = std::fs::read_to_string(&p).ok();
                    }
                }
            }
        }
    } else {
        return Err(ExportError::Pack(format!(
            "input path `{}` does not exist",
            input.display()
        )));
    }

    let address_config = address_raw
        .as_deref()
        .map(parse_address_config)
        .ok_or_else(|| {
            ExportError::Pack(format!(
                "addressconfig.txt not found inside `{}` (pass --address-config <path>)",
                input.display()
            ))
        })?;

    let local_version = version_raw.as_deref().and_then(parse_version_json);
    let local_filelist = filelist_raw
        .as_deref()
        .map(parse_filelist_json)
        .transpose()?
        .unwrap_or_default();

    let mut version_dlc_paths = HashSet::new();
    if let (Some((bin_name, bin_bytes)), Some((meta_name, meta_bytes))) = (il2cpp_bin, il2cpp_meta)
        && !cfg_ocs.is_empty()
        && let Ok(report) = Il2CppDumpReport::recover_from_bytes(
            &bin_name,
            bin_bytes,
            &meta_name,
            meta_bytes,
        )
    {
        let oc_inputs: Vec<OcFileInput<'_>> = cfg_ocs
            .iter()
            .map(|(p, b)| OcFileInput {
                virtual_path: p,
                bytes: b,
            })
            .collect();
        if let Ok(decoded) = decode_oc_batch(&report, &oc_inputs, OcDecodeOptions::default()) {
            for table in decoded.tables {
                for rec in table.records {
                    let Some(obj) = rec.as_object() else {
                        continue;
                    };
                    for field in ["path", "defaultPath"] {
                        if let Some(s) = obj.get(field).and_then(|v| v.as_str()) {
                            let norm = normalize_bundle_rel(s);
                            if !norm.is_empty() {
                                version_dlc_paths.insert(norm);
                            }
                        }
                    }
                    for field in ["model", "replaceSkin"] {
                        if let Some(s) = obj.get(field).and_then(|v| v.as_str()) {
                            let t = s.trim();
                            if !t.is_empty() && !t.eq_ignore_ascii_case("none") && t != "0" {
                                if t.ends_with(".ab") {
                                    version_dlc_paths.insert(normalize_bundle_rel(t));
                                } else {
                                    version_dlc_paths.insert(format!("model/{t}.ab"));
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    Ok(LocalArchiveMetadata {
        address_config,
        local_version,
        local_filelist,
        local_assets,
        version_dlc_paths,
    })
}

fn normalize_bundle_rel(raw: &str) -> String {
    let s = raw.trim().replace('\\', "/");
    let s = s.trim_start_matches('/');
    s.strip_prefix("assets/").unwrap_or(s).to_owned()
}

fn parse_version_json(raw: &str) -> Option<VersionInfo> {
    let clean = raw.trim_start_matches('\u{feff}').trim();
    serde_json::from_str::<VersionInfo>(clean).ok()
}

fn parse_filelist_json(raw: &str) -> ExportResult<Vec<ResFileEntry>> {
    let clean = raw.trim_start_matches('\u{feff}').trim();
    let parsed: ResFileListJson = serde_json::from_str(clean)
        .map_err(|e| ExportError::Pack(format!("failed to parse FileList.txt JSON: {e}")))?;
    Ok(parsed.files)
}

/// Fetches a URL using pure-Rust HTTP/1.1 (`TcpStream`) with redirect handling and `curl` fallback
/// only if redirected to `https://`.
pub fn http_get_bytes(url: &str) -> ExportResult<Vec<u8>> {
    fetch_bytes(url, 60)
}

fn fetch_bytes(url: &str, timeout_secs: u64) -> ExportResult<Vec<u8>> {
    let mut current = url.to_owned();
    for _hop in 0..5 {
        if current.starts_with("https://") {
            let output = std::process::Command::new("curl")
                .args(["-fsSL", "--connect-timeout", "60", "--max-time", &timeout_secs.to_string(), &current])
                .output()
                .map_err(|e| ExportError::Pack(format!("curl fallback failed: {e}")))?;
            if !output.status.success() {
                return Err(ExportError::Pack(format!(
                    "HTTPS request failed for `{current}`: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                )));
            }
            return Ok(output.stdout);
        }
        let rest = current
            .strip_prefix("http://")
            .ok_or_else(|| ExportError::Pack(format!("unsupported CDN URL `{current}`")))?;
        let (host_port, req_path) = match rest.find('/') {
            Some(idx) => (&rest[..idx], &rest[idx..]),
            None => (rest, "/"),
        };
        let (host, port) = if let Some((h, p)) = host_port.rsplit_once(':')
            && let Ok(parsed) = p.parse::<u16>()
        {
            (h, parsed)
        } else {
            (host_port, 80)
        };

        let mut addrs = (host, port)
            .to_socket_addrs()
            .map_err(|e| ExportError::Pack(format!("DNS resolve failed for `{host}`: {e}")))?;
        let addr = addrs
            .next()
            .ok_or_else(|| ExportError::Pack(format!("no socket addresses for `{host}`")))?;

        let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(15))
            .map_err(|e| ExportError::Pack(format!("connect failed to `{host}:{port}`: {e}")))?;
        stream.set_read_timeout(Some(Duration::from_secs(60)))?;
        stream.set_write_timeout(Some(Duration::from_secs(15)))?;

        let req = format!(
            "GET {req_path} HTTP/1.1\r\nHost: {host_port}\r\nUser-Agent: DevX-Unity-Rust/0.1\r\nAccept: */*\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(req.as_bytes())?;

        let mut raw = Vec::new();
        stream.read_to_end(&mut raw)?;
        let header_end = raw
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .ok_or_else(|| ExportError::Pack(format!("malformed HTTP response from `{current}`")))?;
        let header_text = String::from_utf8_lossy(&raw[..header_end]);
        let mut lines = header_text.lines();
        let status_line = lines.next().unwrap_or_default();
        let status_code: u16 = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);

        let mut content_len: Option<usize> = None;
        let mut is_chunked = false;
        let mut location: Option<String> = None;
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                let kl = k.trim().to_ascii_lowercase();
                let val = v.trim();
                match kl.as_str() {
                    "content-length" => content_len = val.parse().ok(),
                    "transfer-encoding" if val.to_ascii_lowercase().contains("chunked") => {
                        is_chunked = true;
                    }
                    "location" => location = Some(val.to_owned()),
                    _ => {}
                }
            }
        }

        if matches!(status_code, 301 | 302 | 303 | 307 | 308)
            && let Some(next_loc) = location
        {
            current = if next_loc.starts_with("http://") || next_loc.starts_with("https://") {
                next_loc
            } else if next_loc.starts_with('/') {
                format!("http://{host_port}{next_loc}")
            } else {
                format!("http://{host_port}/{next_loc}")
            };
            continue;
        }

        if !(200..300).contains(&status_code) {
            return Err(ExportError::Pack(format!(
                "HTTP {status_code} fetching `{current}`"
            )));
        }

        let body_raw = &raw[header_end + 4..];
        let body = if is_chunked {
            decode_chunked_http(body_raw)?
        } else if let Some(len) = content_len {
            if body_raw.len() < len {
                return Err(ExportError::Pack(format!(
                    "truncated HTTP body from `{current}` ({} < {len} bytes)",
                    body_raw.len()
                )));
            }
            body_raw[..len].to_vec()
        } else {
            body_raw.to_vec()
        };
        return Ok(body);
    }

    Err(ExportError::Pack(format!("too many redirects for `{url}`")))
}

fn decode_chunked_http(mut data: &[u8]) -> ExportResult<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let Some(pos) = data.windows(2).position(|w| w == b"\r\n") else {
            return Err(ExportError::Pack("malformed chunked HTTP stream".to_owned()));
        };
        let size_line = String::from_utf8_lossy(&data[..pos]);
        let size_hex = size_line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_hex, 16)
            .map_err(|_| ExportError::Pack(format!("invalid HTTP chunk size `{size_hex}`")))?;
        data = &data[pos + 2..];
        if size == 0 {
            break;
        }
        if data.len() < size + 2 {
            return Err(ExportError::Pack("truncated HTTP chunk".to_owned()));
        }
        out.extend_from_slice(&data[..size]);
        data = &data[size + 2..];
    }
    Ok(out)
}

/// Resolves the live CDN manifest against the local APK/workspace and produces a filtered
/// [`CdnDownloadPlan`] without downloading bundle payloads yet.
pub fn plan_cdn_download(input: &Path, opts: &CdnDownloadOptions) -> ExportResult<CdnDownloadPlan> {
    let local = inspect_local_source(input, opts.address_config_override.as_deref())?;
    let res_base = local
        .address_config
        .android_res_addr
        .clone()
        .ok_or_else(|| ExportError::Pack("AndroidResAddr missing in addressconfig.txt".to_owned()))?;
    let res_base = if res_base.ends_with('/') {
        res_base
    } else {
        format!("{res_base}/")
    };
    let filelist_url = local
        .address_config
        .android_file_list_addr
        .clone()
        .unwrap_or_else(|| format!("{res_base}version/FileList.txt"));

    let server_version = local
        .address_config
        .android_version_addr
        .as_deref()
        .and_then(|url| http_get_bytes(url).ok())
        .and_then(|bytes| parse_version_json(&String::from_utf8_lossy(&bytes)));

    let server_bytes = http_get_bytes(&filelist_url)?;
    let server_filelist = parse_filelist_json(&String::from_utf8_lossy(&server_bytes))?;

    let mut local_fl_map: HashMap<String, ResFileEntry> =
        HashMap::with_capacity(local.local_filelist.len());
    for entry in &local.local_filelist {
        local_fl_map.insert(entry.path.clone(), entry.clone());
    }
    let mut server_fl_map: HashMap<String, ResFileEntry> =
        HashMap::with_capacity(server_filelist.len());
    for entry in &server_filelist {
        server_fl_map.insert(entry.path.clone(), entry.clone());
    }

    let mut items = Vec::new();
    match opts.mode {
        CdnDownloadMode::OurVersionMissing => {
            let mut candidate_paths: BTreeSet<String> = BTreeSet::new();
            for entry in &local.local_filelist {
                if !local.local_assets.contains(&entry.path) {
                    candidate_paths.insert(entry.path.clone());
                }
            }
            for dlc_path in &local.version_dlc_paths {
                if !local.local_assets.contains(dlc_path) {
                    candidate_paths.insert(dlc_path.clone());
                }
            }
            for path in candidate_paths {
                let (entry, from_apk_filelist) = if let Some(e) = local_fl_map.get(&path) {
                    (e.clone(), true)
                } else if let Some(e) = server_fl_map.get(&path) {
                    (e.clone(), false)
                } else {
                    continue;
                };
                let url = build_cdn_file_url(&res_base, &entry);
                items.push(CdnPlannedFile {
                    in_apk_res_divide: local.version_dlc_paths.contains(&entry.path),
                    entry,
                    url,
                    from_apk_filelist,
                });
            }
        }
        CdnDownloadMode::AllMissing => {
            for entry in &server_filelist {
                if local.local_assets.contains(&entry.path) {
                    continue;
                }
                let url = build_cdn_file_url(&res_base, entry);
                items.push(CdnPlannedFile {
                    from_apk_filelist: local_fl_map.contains_key(&entry.path),
                    in_apk_res_divide: local.version_dlc_paths.contains(&entry.path),
                    entry: entry.clone(),
                    url,
                });
            }
        }
        CdnDownloadMode::Full => {
            for entry in &server_filelist {
                let url = build_cdn_file_url(&res_base, entry);
                items.push(CdnPlannedFile {
                    from_apk_filelist: local_fl_map.contains_key(&entry.path),
                    in_apk_res_divide: local.version_dlc_paths.contains(&entry.path),
                    entry: entry.clone(),
                    url,
                });
            }
        }
    }

    items.retain(|it| {
        if opts.vehicles_only && !is_vehicle_bundle_path(&it.entry.path) {
            return false;
        }
        if let Some(pt) = opts.pkg_type
            && it.entry.packege_type != pt
        {
            return false;
        }
        matches_filters(&it.entry.path, &opts.filters)
    });
    items.sort_by(|a, b| a.entry.path.cmp(&b.entry.path));
    if let Some(lim) = opts.limit {
        items.truncate(lim);
    }

    let mut category_counts: BTreeMap<String, (usize, u64)> = BTreeMap::new();
    let mut total_bytes = 0u64;
    for item in &items {
        total_bytes = total_bytes.saturating_add(item.entry.size);
        let cat = item
            .entry
            .path
            .split('/')
            .next()
            .unwrap_or("(root)")
            .to_owned();
        let slot = category_counts.entry(cat).or_insert((0, 0));
        slot.0 += 1;
        slot.1 = slot.1.saturating_add(item.entry.size);
    }

    Ok(CdnDownloadPlan {
        address_config: local.address_config,
        local_version: local.local_version,
        server_version,
        res_base_url: res_base,
        filelist_url,
        local_asset_count: local.local_assets.len(),
        local_filelist_count: local.local_filelist.len(),
        server_filelist_count: server_filelist.len(),
        version_dlc_path_count: local.version_dlc_paths.len(),
        items,
        category_counts,
        total_bytes,
    })
}

/// Downloads and MD5/size-verifies every planned bundle in `plan` into `out_dir` using up to
/// `jobs` parallel HTTP worker threads.
pub fn execute_cdn_download<F>(
    plan: &CdnDownloadPlan,
    out_dir: &Path,
    jobs: usize,
    on_progress: Option<F>,
) -> ExportResult<CdnDownloadReport>
where
    F: Fn(CdnProgressEvent) + Send + Sync,
{
    std::fs::create_dir_all(out_dir)?;
    #[derive(Default)]
    struct DownloadAccum {
        downloaded: usize,
        skipped_existing: usize,
        failed: usize,
        bytes_downloaded: u64,
        errors: Vec<String>,
        downloaded_files: Vec<String>,
    }

    let total = plan.items.len();
    let queue: Mutex<VecDeque<&CdnPlannedFile>> = Mutex::new(plan.items.iter().collect());
    let done_count = AtomicUsize::new(0);
    let results: Mutex<DownloadAccum> = Mutex::new(DownloadAccum::default());

    let worker_count = jobs.clamp(1, 16).min(total.max(1));
    std::thread::scope(|scope| {
        for _ in 0..worker_count {
            scope.spawn(|| {
                loop {
                    let next = {
                        let Ok(mut guard) = queue.lock() else {
                            return;
                        };
                        guard.pop_front()
                    };
                    let Some(item) = next else {
                        return;
                    };
                    let rel = Path::new(&item.entry.path);
                    let dest = out_dir.join(rel);
                    if let Some(parent) = dest.parent()
                        && let Err(e) = std::fs::create_dir_all(parent)
                    {
                        if let Ok(mut rg) = results.lock() {
                            rg.failed += 1;
                            rg.errors.push(format!("{}: create_dir_all failed: {e}", item.entry.path));
                        }
                        let cur = done_count.fetch_add(1, Ordering::Relaxed) + 1;
                        if let Some(cb) = &on_progress {
                            cb(CdnProgressEvent {
                                completed: cur,
                                total,
                                path: item.entry.path.clone(),
                                bytes: 0,
                                cached: false,
                            });
                        }
                        continue;
                    }

                    if dest.is_file()
                        && let Ok(existing_bytes) = std::fs::read(&dest)
                        && is_valid_downloaded_payload(&existing_bytes, &item.entry)
                    {
                        if let Ok(mut rg) = results.lock() {
                            rg.skipped_existing += 1;
                            rg.downloaded_files.push(item.entry.path.clone());
                        }
                        let cur = done_count.fetch_add(1, Ordering::Relaxed) + 1;
                        if let Some(cb) = &on_progress {
                            cb(CdnProgressEvent {
                                completed: cur,
                                total,
                                path: item.entry.path.clone(),
                                bytes: existing_bytes.len() as u64,
                                cached: true,
                            });
                        }
                        continue;
                    }

                    let timeout_secs = (60 + item.entry.size.div_ceil(128 * 1024)).min(30 * 60);
                    match fetch_bytes(&item.url, timeout_secs) {
                        Ok(bytes) => {
                            if !is_valid_downloaded_payload(&bytes, &item.entry) {
                                let got_md5 = md5_hex(&bytes);
                                if let Ok(mut rg) = results.lock() {
                                    rg.failed += 1;
                                    rg.errors.push(format!(
                                        "{}: verification mismatch (got {} B / {}, expected {} B / {})",
                                        item.entry.path,
                                        bytes.len(),
                                        got_md5,
                                        item.entry.size,
                                        item.entry.md5
                                    ));
                                }
                            } else {
                                let part_path = PathBuf::from(format!("{}.part", dest.display()));
                                let write_res = std::fs::write(&part_path, &bytes)
                                    .and_then(|()| std::fs::rename(&part_path, &dest));
                                match write_res {
                                    Ok(()) => {
                                        if let Ok(mut rg) = results.lock() {
                                            rg.downloaded += 1;
                                            rg.bytes_downloaded = rg.bytes_downloaded.saturating_add(bytes.len() as u64);
                                            rg.downloaded_files.push(item.entry.path.clone());
                                        }
                                    }
                                    Err(e) => {
                                        let _ = std::fs::remove_file(&part_path);
                                        if let Ok(mut rg) = results.lock() {
                                            rg.failed += 1;
                                            rg.errors.push(format!("{}: write failed: {e}", item.entry.path));
                                        }
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            if let Ok(mut rg) = results.lock() {
                                rg.failed += 1;
                                rg.errors.push(format!("{}: {e}", item.entry.path));
                            }
                        }
                    }

                    let cur = done_count.fetch_add(1, Ordering::Relaxed) + 1;
                    if let Some(cb) = &on_progress {
                        cb(CdnProgressEvent {
                            completed: cur,
                            total,
                            path: item.entry.path.clone(),
                            bytes: item.entry.size,
                            cached: false,
                        });
                    }
                }
            });
        }
    });

    let mut accum = results.into_inner().unwrap_or_else(|e| e.into_inner());
    accum.errors.sort();
    accum.downloaded_files.sort();

    let report = CdnDownloadReport {
        output_dir: out_dir.to_path_buf(),
        downloaded: accum.downloaded,
        skipped_existing: accum.skipped_existing,
        failed: accum.failed,
        bytes_downloaded: accum.bytes_downloaded,
        bytes_total_planned: plan.total_bytes,
        errors: accum.errors,
        downloaded_files: accum.downloaded_files,
    };

    let manifest_path = out_dir.join("cdn_manifest_summary.json");
    if let Ok(json_bytes) = serde_json::to_vec_pretty(&serde_json::json!({
        "local_version": plan.local_version,
        "server_version": plan.server_version,
        "res_base_url": plan.res_base_url,
        "filelist_url": plan.filelist_url,
        "upd_server_address": plan.address_config.upd_server_address,
        "upd_server_is_private_lan": plan.address_config.upd_server_is_private_lan,
        "report": report,
    })) {
        let _ = std::fs::write(manifest_path, json_bytes);
    }

    Ok(report)
}

fn is_valid_downloaded_payload(bytes: &[u8], entry: &ResFileEntry) -> bool {
    if entry.size > 0 && bytes.len() as u64 != entry.size {
        return false;
    }
    if !entry.md5.is_empty() && !md5_hex(bytes).eq_ignore_ascii_case(entry.md5.trim()) {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5_matches_rfc1321_vectors() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(
            md5_hex(b"message digest"),
            "f96b697d7cb7938d525a2f31aaf161d0"
        );
    }

    #[test]
    fn parses_address_config_and_detects_private_upd_ip() {
        let sample = "\
AndroidVersionAddr = http://wmcq-cdn-aws.herogame.com/sc/UpdateAndroidLite/version/version.txt
AndroidResAddr = http://wmcq-cdn-aws.herogame.com/sc/UpdateAndroidLite/
AndroidFileListAddr = http://wmcq-cdn-aws.herogame.com/sc/UpdateAndroidLite/version/FileList.txt
UpdServerAddress = 10.0.12.84:6666
";
        let cfg = parse_address_config(sample);
        assert_eq!(
            cfg.android_res_addr.as_deref(),
            Some("http://wmcq-cdn-aws.herogame.com/sc/UpdateAndroidLite/")
        );
        assert_eq!(cfg.upd_server_address.as_deref(), Some("10.0.12.84:6666"));
        assert!(cfg.upd_server_is_private_lan);
        assert!(!is_private_lan_endpoint("wmcq-cdn-aws.herogame.com:80"));
    }

    #[test]
    fn builds_il2cpp_download_url_with_escaped_filename_and_md5() {
        let entry = ResFileEntry {
            path: "model/car kuanglong.ab".to_owned(),
            md5: "b0684d4fb10ad500865156b29aa2de94".to_owned(),
            size: 3802429,
            packege_type: 9,
        };
        assert_eq!(
            build_cdn_file_url("http://wmcq-cdn-aws.herogame.com/sc/UpdateAndroidLite/", &entry),
            "http://wmcq-cdn-aws.herogame.com/sc/UpdateAndroidLite/model/car%20kuanglong.ab?v=b0684d4fb10ad500865156b29aa2de94"
        );
    }

    #[test]
    fn normalizes_paths_and_detects_vehicle_bundles() {
        assert_eq!(normalize_bundle_rel(r" /assets\model\car_01.ab "), "model/car_01.ab");
        assert_eq!(normalize_bundle_rel(r"\model\car_kuanglongtk_01.ab"), "model/car_kuanglongtk_01.ab");
        assert!(is_vehicle_bundle_path("model/car_kuanglongtk_01.ab"));
        assert!(is_vehicle_bundle_path("model/plane_wuzhuangzsj_01.ab"));
        assert!(!is_vehicle_bundle_path("scene/junshijidi_terrain_15.ab"));
    }
}
