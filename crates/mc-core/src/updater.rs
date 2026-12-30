use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

pub const GITHUB_OWNER: &str = "PabloRS98";
pub const GITHUB_REPO: &str = "Helicon";
pub const GITHUB_RELEASES_LATEST_URL: &str =
    "https://api.github.com/repos/PabloRS98/Helicon/releases/latest";
pub const GITHUB_RELEASES_DOWNLOAD_PREFIX: &str =
    "https://github.com/PabloRS98/Helicon/releases/download/";
pub const GITHUB_RELEASES_PAGE_URL: &str = "https://github.com/PabloRS98/Helicon/releases/latest";
pub const UNINSTALL_REG_KEY: &str =
    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Helicon";
pub const SHA256SUMS_FILENAME: &str = "SHA256SUMS.txt";

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Identificador pre-release según SemVer 2.0.0.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreReleaseId {
    Numeric(u64),
    AlphaNumeric(String),
}

impl Ord for PreReleaseId {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (PreReleaseId::Numeric(a), PreReleaseId::Numeric(b)) => a.cmp(b),
            (PreReleaseId::Numeric(_), PreReleaseId::AlphaNumeric(_)) => Ordering::Less,
            (PreReleaseId::AlphaNumeric(_), PreReleaseId::Numeric(_)) => Ordering::Greater,
            (PreReleaseId::AlphaNumeric(a), PreReleaseId::AlphaNumeric(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for PreReleaseId {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Versión SemVer 2.0.0 con soporte completo para pre-release numéricos/alfanuméricos.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    #[serde(skip)]
    pub pre_release: Vec<PreReleaseId>,
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self.major, self.minor, self.patch).cmp(&(other.major, other.minor, other.patch)) {
            Ordering::Equal => match (self.pre_release.is_empty(), other.pre_release.is_empty()) {
                (true, true) => Ordering::Equal,
                // Una versión estable siempre es mayor que su pre-release (1.0.0-rc.10 < 1.0.0).
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => {
                    for (a, b) in self.pre_release.iter().zip(other.pre_release.iter()) {
                        let c = a.cmp(b);
                        if c != Ordering::Equal {
                            return c;
                        }
                    }
                    self.pre_release.len().cmp(&other.pre_release.len())
                }
            },
            ord => ord,
        }
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Parsea una cadena SemVer 2.0.0 (admite prefijo `v`/`V` y build metadata `+...`).
pub fn parse_semver(raw: &str) -> Option<SemVer> {
    let cleaned = raw.trim().trim_start_matches(['v', 'V']);
    if cleaned.is_empty() {
        return None;
    }
    let without_build = cleaned.split('+').next()?;
    let (core, pre_opt) = match without_build.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (without_build, None),
    };

    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }

    let mut pre_release = Vec::new();
    if let Some(pre) = pre_opt {
        if pre.is_empty() {
            return None;
        }
        for id in pre.split('.') {
            if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                return None;
            }
            if id.chars().all(|c| c.is_ascii_digit()) {
                // Según SemVer 2.0.0, identificadores numéricos no llevan ceros a la izquierda salvo "0".
                if id.len() > 1 && id.starts_with('0') {
                    return None;
                }
                let n = id.parse::<u64>().ok()?;
                pre_release.push(PreReleaseId::Numeric(n));
            } else {
                pre_release.push(PreReleaseId::AlphaNumeric(id.to_string()));
            }
        }
    }

    Some(SemVer {
        major,
        minor,
        patch,
        pre_release,
    })
}

/// Devuelve `true` si `candidate` es estrictamente más reciente que `current` según SemVer 2.0.0.
pub fn is_newer(current: &str, candidate: &str) -> bool {
    match (parse_semver(current), parse_semver(candidate)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub has_update: bool,
    pub release_url: String,
    pub release_notes: Option<String>,
    pub asset_name: Option<String>,
    pub download_url: Option<String>,
    pub checksums_url: Option<String>,
}

/// Valida que la URL pertenezca estrictamente a las descargas de GitHub Releases del repo.
pub fn is_allowed_download_url(url: &str) -> bool {
    let trimmed = url.trim();
    trimmed.starts_with(GITHUB_RELEASES_DOWNLOAD_PREFIX) && !trimmed.contains("..")
}

/// Bloquea autoactualizaciones cuando el binario corre desde una carpeta de desarrollo (`\target\` / `/target/`).
pub fn is_dev_binary_path(path: &Path) -> bool {
    let s = path.to_string_lossy().to_ascii_lowercase();
    s.contains("\\target\\") || s.contains("/target/")
}

/// Detecta si el binario se ejecuta desde un gestor de paquetes gestionado o carpeta de desarrollo.
pub fn detect_managed_install(path: &Path) -> Option<&'static str> {
    if is_dev_binary_path(path) {
        return Some("desarrollo (/target/)");
    }
    if std::env::var_os("FLATPAK_ID").is_some() {
        return Some("Flatpak");
    }
    let s = path
        .to_string_lossy()
        .to_ascii_lowercase()
        .replace('\\', "/");
    if s.contains("/windowsapps/") {
        return Some("Microsoft Store");
    }
    if s.contains("/microsoft/winget/packages/") || s.contains("/winget/packages/") {
        return Some("Winget");
    }
    if s.contains("/scoop/apps/") {
        return Some("Scoop");
    }
    if s.contains("/opt/homebrew/")
        || s.contains("/home/linuxbrew/")
        || s.contains("/usr/local/cellar/")
        || s.contains("/homebrew/cellar/")
    {
        return Some("Homebrew");
    }
    if s.starts_with("/app/bin/") {
        return Some("Flatpak");
    }
    None
}

/// Devuelve el motivo en español si la autoactualización in-app está desactivada para este binario.
pub fn self_update_blocked_reason(path: &Path) -> Option<String> {
    detect_managed_install(path).map(|source| {
        format!(
            "Autoactualización desactivada: esta instancia se ejecuta desde {source}. Actualiza desde ese canal o descarga la release en GitHub."
        )
    })
}

/// Parsea `SHA256SUMS.txt` en formato `<hash>  <archivo>` (admite espacios, tabulador, `*` y CRLF).
pub fn parse_sha256sums(content: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(hash_raw) = parts.next() else {
            continue;
        };
        let Some(name_raw) = parts.next() else {
            continue;
        };
        let hash = hash_raw.to_ascii_lowercase();
        if hash.len() != 64 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
            continue;
        }
        let name = name_raw.trim_start_matches('*').trim().to_string();
        if !name.is_empty() {
            map.insert(name, hash);
        }
    }
    map
}

/// Calcula el SHA-256 en hex minúsculas de un archivo en disco.
pub fn sha256_file_hex(path: &Path) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|e| format!("No se pudo leer {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    Ok(hex::encode(hasher.finalize()))
}

/// Verifica que un archivo coincida exactamente con su hash esperado en `SHA256SUMS.txt`.
pub fn verify_file_sha256(path: &Path, expected_hex: &str) -> Result<(), String> {
    let expected = expected_hex.trim().to_ascii_lowercase();
    if expected.len() != 64 || !expected.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("Hash SHA-256 esperado inválido".to_string());
    }
    let actual = sha256_file_hex(path)?;
    if actual != expected {
        return Err(format!(
            "SHA-256 no coincide (esperado: {expected}, obtenido: {actual})"
        ));
    }
    Ok(())
}

fn pick_asset(assets: &[Value], os: &str) -> Option<(String, String)> {
    let preferred_patterns: &[&str] = match os {
        "windows" => &[
            "_windows_x64.exe",
            "_windows_x64.msi",
            "-windows-x64.exe",
            ".exe",
            ".msi",
        ],
        "macos" => &["_macos_aarch64.dmg", "_macos_x64.dmg", ".dmg"],
        _ => &[
            "_linux_amd64.appimage",
            "_linux_amd64.deb",
            ".appimage",
            ".deb",
        ],
    };

    for suffix in preferred_patterns {
        for asset in assets {
            let name = asset.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(suffix) {
                if let Some(url) = asset.get("browser_download_url").and_then(|v| v.as_str()) {
                    if is_allowed_download_url(url) {
                        return Some((name.to_string(), url.to_string()));
                    }
                }
            }
        }
    }
    None
}

fn find_checksums_url(assets: &[Value]) -> Option<String> {
    for asset in assets {
        let name = asset.get("name").and_then(|v| v.as_str()).unwrap_or("");
        if name.eq_ignore_ascii_case(SHA256SUMS_FILENAME) {
            if let Some(url) = asset.get("browser_download_url").and_then(|v| v.as_str()) {
                if is_allowed_download_url(url) {
                    return Some(url.to_string());
                }
            }
        }
    }
    None
}

pub fn parse_release_json(current_version: &str, json: &Value, os: &str) -> Option<UpdateInfo> {
    let tag = json.get("tag_name").and_then(|v| v.as_str())?;
    let _ = parse_semver(tag)?;
    let _ = parse_semver(current_version)?;
    let release_url = json
        .get("html_url")
        .and_then(|v| v.as_str())
        .unwrap_or(GITHUB_RELEASES_PAGE_URL)
        .to_string();
    let release_notes = json
        .get("body")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    let assets = json
        .get("assets")
        .and_then(|v| v.as_array())
        .map(|a| a.as_slice())
        .unwrap_or(&[]);
    let (asset_name, download_url) = match pick_asset(assets, os) {
        Some((n, u)) => (Some(n), Some(u)),
        None => (None, None),
    };
    let checksums_url = find_checksums_url(assets);

    Some(UpdateInfo {
        current_version: current_version.trim_start_matches(['v', 'V']).to_string(),
        latest_version: tag.trim_start_matches(['v', 'V']).to_string(),
        has_update: is_newer(current_version, tag),
        release_url,
        release_notes,
        asset_name,
        download_url,
        checksums_url,
    })
}

/// Descarga texto HTTPS (usando `curl.exe` oculto con `CREATE_NO_WINDOW` en Windows).
#[cfg(windows)]
fn fetch_https_text(url: &str, current_version: &str) -> Result<String, String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    let output = Command::new("curl.exe")
        .creation_flags(CREATE_NO_WINDOW)
        .args([
            "--proto",
            "=https",
            "--tlsv1.2",
            "-fsSL",
            "--max-time",
            "15",
            "-H",
            "Accept: application/vnd.github+json",
            "-A",
            &format!("Helicon-Desktop/{current_version}"),
            url,
        ])
        .output()
        .map_err(|e| format!("No se pudo ejecutar curl.exe: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("curl.exe falló: {}", stderr.trim()));
    }
    String::from_utf8(output.stdout).map_err(|e| format!("Respuesta UTF-8 inválida: {e}"))
}

/// Descarga un archivo HTTPS a disco (usando `curl.exe` oculto con `CREATE_NO_WINDOW` en Windows).
#[cfg(windows)]
fn download_https_file(url: &str, dest: &Path, current_version: &str) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    if !is_allowed_download_url(url) {
        return Err(format!("URL de descarga no permitida: {url}"));
    }

    let output = Command::new("curl.exe")
        .creation_flags(CREATE_NO_WINDOW)
        .args([
            "--proto",
            "=https",
            "--tlsv1.2",
            "-fsSL",
            "--max-time",
            "120",
            "-A",
            &format!("Helicon-Desktop/{current_version}"),
            "-o",
            &dest.to_string_lossy(),
            url,
        ])
        .output()
        .map_err(|e| format!("No se pudo ejecutar curl.exe: {e}"))?;

    if !output.status.success() {
        let _ = fs::remove_file(dest);
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("Error descargando archivo: {}", stderr.trim()));
    }
    Ok(())
}

/// Consulta `releases/latest` en GitHub sin bloquear el hilo de UI.
pub async fn check_for_updates(current_version: &str) -> Result<UpdateInfo, String> {
    #[cfg(windows)]
    {
        let ver = current_version.to_string();
        let raw =
            tokio::task::spawn_blocking(move || fetch_https_text(GITHUB_RELEASES_LATEST_URL, &ver))
                .await
                .map_err(|e| format!("Hilo de comprobación interrumpido: {e}"))??;
        let json: Value =
            serde_json::from_str(&raw).map_err(|e| format!("JSON inválido de GitHub: {e}"))?;
        parse_release_json(current_version, &json, "windows")
            .ok_or_else(|| "No se pudo extraer versión SemVer 2.0.0 de la release".to_string())
    }

    #[cfg(not(windows))]
    {
        let client = reqwest::Client::builder()
            .user_agent(format!("Helicon-Desktop/{current_version}"))
            .min_tls_version(reqwest::tls::Version::TLS_1_2)
            .https_only(true)
            .timeout(std::time::Duration::from_secs(15))
            .build()
            .map_err(|e| format!("Error creando cliente HTTP: {e}"))?;

        let resp = client
            .get(GITHUB_RELEASES_LATEST_URL)
            .header("Accept", "application/vnd.github+json")
            .send()
            .await
            .map_err(|e| format!("Error consultando GitHub Releases: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("GitHub Releases devolvió HTTP {}", resp.status()));
        }

        let json: Value = resp
            .json()
            .await
            .map_err(|e| format!("JSON inválido de GitHub Releases: {e}"))?;

        parse_release_json(current_version, &json, std::env::consts::OS)
            .ok_or_else(|| "No se pudo extraer versión SemVer 2.0.0 de la release".to_string())
    }
}

/// Descarga y verifica fail-closed el binario y `SHA256SUMS.txt`.
pub async fn download_and_verify_release(
    info: &UpdateInfo,
    dest_path: &Path,
) -> Result<(), String> {
    let asset_name = info
        .asset_name
        .as_deref()
        .ok_or_else(|| "La release no incluye instalador compatible".to_string())?;
    let download_url = info
        .download_url
        .as_deref()
        .ok_or_else(|| "Falta URL de descarga en la release".to_string())?;
    let checksums_url = info
        .checksums_url
        .as_deref()
        .ok_or_else(|| "Falta SHA256SUMS.txt en la release (abortado por seguridad)".to_string())?;

    if !is_allowed_download_url(download_url) || !is_allowed_download_url(checksums_url) {
        return Err("URL de descarga fuera del repositorio oficial (abortado)".to_string());
    }

    let sums_tmp = dest_path.with_extension("SHA256SUMS.tmp");
    let current_ver = info.current_version.clone();

    #[cfg(windows)]
    {
        let dl_url = download_url.to_string();
        let cs_url = checksums_url.to_string();
        let dest_c = dest_path.to_path_buf();
        let sums_c = sums_tmp.clone();
        tokio::task::spawn_blocking(move || {
            download_https_file(&cs_url, &sums_c, &current_ver)?;
            if let Err(e) = download_https_file(&dl_url, &dest_c, &current_ver) {
                let _ = fs::remove_file(&sums_c);
                return Err(e);
            }
            Ok(())
        })
        .await
        .map_err(|e| format!("Hilo de descarga interrumpido: {e}"))??;
    }

    #[cfg(not(windows))]
    {
        let client = reqwest::Client::builder()
            .user_agent(format!("Helicon-Desktop/{current_ver}"))
            .min_tls_version(reqwest::tls::Version::TLS_1_2)
            .https_only(true)
            .timeout(std::time::Duration::from_secs(120))
            .build()
            .map_err(|e| format!("Error creando cliente HTTP: {e}"))?;

        let sums_bytes = client
            .get(checksums_url)
            .send()
            .await
            .map_err(|e| format!("Error descargando SHA256SUMS.txt: {e}"))?
            .error_for_status()
            .map_err(|e| format!("Error HTTP en SHA256SUMS.txt: {e}"))?
            .bytes()
            .await
            .map_err(|e| format!("Error leyendo SHA256SUMS.txt: {e}"))?;
        fs::write(&sums_tmp, &sums_bytes)
            .map_err(|e| format!("No se pudo guardar SHA256SUMS.txt temporal: {e}"))?;

        let bin_bytes = match client
            .get(download_url)
            .send()
            .await
            .and_then(|r| r.error_for_status())
        {
            Ok(resp) => match resp.bytes().await {
                Ok(b) => b,
                Err(e) => {
                    let _ = fs::remove_file(&sums_tmp);
                    return Err(format!("Error leyendo binario: {e}"));
                }
            },
            Err(e) => {
                let _ = fs::remove_file(&sums_tmp);
                return Err(format!("Error descargando binario: {e}"));
            }
        };
        if let Err(e) = fs::write(dest_path, &bin_bytes) {
            let _ = fs::remove_file(&sums_tmp);
            let _ = fs::remove_file(dest_path);
            return Err(format!("No se pudo escribir binario temporal: {e}"));
        }
    }

    let sums_content = fs::read_to_string(&sums_tmp).unwrap_or_default();
    let _ = fs::remove_file(&sums_tmp);
    let parsed_sums = parse_sha256sums(&sums_content);
    let expected_hash = match parsed_sums.get(asset_name) {
        Some(h) => h.clone(),
        None => {
            let _ = fs::remove_file(dest_path);
            return Err(format!(
                "No se encontró el hash de '{asset_name}' en SHA256SUMS.txt (abortado)"
            ));
        }
    };

    if let Err(e) = verify_file_sha256(dest_path, &expected_hash) {
        let _ = fs::remove_file(dest_path);
        return Err(e);
    }

    Ok(())
}

/// Elimina cualquier `<app>.old.exe` sobrante en el arranque.
pub fn cleanup_old_executable(current_exe: &Path) {
    let old_path = old_exe_path(current_exe);
    if old_path.exists() {
        let _ = fs::remove_file(&old_path);
    }
}

pub fn new_exe_path(current_exe: &Path) -> PathBuf {
    let stem = current_exe
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("helicon");
    let ext = current_exe
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("exe");
    current_exe.with_file_name(format!("{stem}.new.{ext}"))
}

pub fn old_exe_path(current_exe: &Path) -> PathBuf {
    let stem = current_exe
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("helicon");
    let ext = current_exe
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("exe");
    current_exe.with_file_name(format!("{stem}.old.{ext}"))
}

/// Reemplazo en caliente con rollback inmediato si falla el segundo `rename`.
pub fn swap_executable_atomic(current_exe: &Path, new_exe: &Path) -> Result<(), String> {
    let old_exe = old_exe_path(current_exe);
    if old_exe.exists() {
        let _ = fs::remove_file(&old_exe);
    }
    fs::rename(current_exe, &old_exe)
        .map_err(|e| format!("No se pudo renombrar el ejecutable actual: {e}"))?;
    if let Err(e) = fs::rename(new_exe, current_exe) {
        // Rollback inmediato para dejar la app funcional.
        let _ = fs::rename(&old_exe, current_exe);
        return Err(format!(
            "No se pudo mover la nueva versión en su sitio (rollback realizado): {e}"
        ));
    }
    Ok(())
}

/// Actualiza `DisplayVersion` en HKCU si existe la clave de desinstalación de Windows.
#[cfg(windows)]
pub fn update_windows_uninstall_version(new_version: &str) {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    let exists = Command::new("reg.exe")
        .creation_flags(CREATE_NO_WINDOW)
        .args(["query", UNINSTALL_REG_KEY])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);

    if exists {
        let _ = Command::new("reg.exe")
            .creation_flags(CREATE_NO_WINDOW)
            .args([
                "add",
                UNINSTALL_REG_KEY,
                "/v",
                "DisplayVersion",
                "/t",
                "REG_SZ",
                "/d",
                new_version.trim_start_matches(['v', 'V']),
                "/f",
            ])
            .output();
    }
}

#[cfg(not(windows))]
pub fn update_windows_uninstall_version(_new_version: &str) {}

/// Espera a que termine `--wait-pid <PID>` (máximo 20 s) antes de adquirir el lock de instancia única.
pub fn wait_for_pid_exit(pid: u32) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while std::time::Instant::now() < deadline {
        if !is_pid_alive(pid) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

#[cfg(windows)]
fn is_pid_alive(pid: u32) -> bool {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    let out = Command::new("tasklist.exe")
        .creation_flags(CREATE_NO_WINDOW)
        .args(["/FI", &format!("PID eq {pid}"), "/NH"])
        .output();
    match out {
        Ok(o) => String::from_utf8_lossy(&o.stdout).contains(&pid.to_string()),
        Err(_) => false,
    }
}

#[cfg(not(windows))]
fn is_pid_alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

/// Extrae el valor de `--wait-pid <PID>` si está presente en los argumentos.
pub fn parse_wait_pid_arg(args: &[String]) -> Option<u32> {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--wait-pid" {
            return iter.next().and_then(|s| s.parse::<u32>().ok());
        }
        if let Some(rest) = arg.strip_prefix("--wait-pid=") {
            return rest.parse::<u32>().ok();
        }
    }
    None
}

/// Descarga, verifica SHA-256, hace swap atómico, actualiza registro en Windows y relanza con `--wait-pid`.
pub async fn perform_self_update(info: &UpdateInfo) -> Result<(), String> {
    let current_exe = std::env::current_exe()
        .map_err(|e| format!("No se pudo determinar la ruta del ejecutable: {e}"))?;

    if let Some(reason) = self_update_blocked_reason(&current_exe) {
        return Err(reason);
    }

    let new_exe = new_exe_path(&current_exe);
    download_and_verify_release(info, &new_exe).await?;

    if let Err(e) = swap_executable_atomic(&current_exe, &new_exe) {
        let _ = fs::remove_file(&new_exe);
        return Err(e);
    }

    update_windows_uninstall_version(&info.latest_version);

    let pid = std::process::id();
    std::process::Command::new(&current_exe)
        .args(["--wait-pid", &pid.to_string()])
        .spawn()
        .map_err(|e| format!("Actualizado, pero no se pudo relanzar la aplicación: {e}"))?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn semver_parsing_and_prerelease_comparison() {
        assert_eq!(parse_semver("invalid"), None);
        assert_eq!(parse_semver("1.2.3.4"), None);
        assert_eq!(parse_semver("1.2"), None);
        assert_eq!(parse_semver("1.0.0-01"), None);
        assert_eq!(parse_semver("1.0.0-"), None);

        let v = parse_semver("v2.1.3-rc.2+build.45").unwrap();
        assert_eq!(v.major, 2);
        assert_eq!(v.minor, 1);
        assert_eq!(v.patch, 3);
        assert_eq!(
            v.pre_release,
            vec![
                PreReleaseId::AlphaNumeric("rc".to_string()),
                PreReleaseId::Numeric(2),
            ]
        );

        assert!(is_newer("1.0.0-rc.2", "1.0.0-rc.10"));
        assert!(is_newer("1.0.0-rc.10", "1.0.0"));
        assert!(is_newer("1.0.0-alpha.1", "1.0.0-beta.1"));
        assert!(!is_newer("1.0.0", "1.0.0-rc.10"));
        assert!(!is_newer("2.0.0", "v2.0.0+build.99"));
        assert!(is_newer("2.0.0", "v2.0.1"));
        assert!(is_newer("2.0.9", "2.1.0"));
    }

    #[test]
    fn sha256sums_parser_and_verification() {
        let content = "\
# comment line
a3f1e2d3c4b5a6978877665544332211ffeeddccbbaa99887766554433221100  Helicon-2.1.0-windows-x64.exe\r
DEADBEEF00000000000000000000000000000000000000000000000000000000 *Helicon-2.1.0-windows-x64-portable.zip
short_hash  broken.exe
";
        let map = parse_sha256sums(content);
        assert_eq!(map.len(), 2);
        assert_eq!(
            map.get("Helicon-2.1.0-windows-x64.exe").map(String::as_str),
            Some("a3f1e2d3c4b5a6978877665544332211ffeeddccbbaa99887766554433221100")
        );
        assert_eq!(
            map.get("Helicon-2.1.0-windows-x64-portable.zip")
                .map(String::as_str),
            Some("deadbeef00000000000000000000000000000000000000000000000000000000")
        );

        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("sample.bin");
        fs::write(&f, b"helicon-test").unwrap();
        let real = sha256_file_hex(&f).unwrap();
        assert!(verify_file_sha256(&f, &real).is_ok());
        assert!(verify_file_sha256(&f, &real.to_uppercase()).is_ok());
        assert!(verify_file_sha256(&f, &"0".repeat(64)).is_err());
    }

    #[test]
    fn allowed_urls_and_dev_guard() {
        assert!(is_allowed_download_url(
            "https://github.com/PabloRS98/Helicon/releases/download/v2.1.0/Helicon-2.1.0-windows-x64.exe"
        ));
        assert!(!is_allowed_download_url("https://evil.example.com/a.exe"));
        assert!(!is_allowed_download_url(
            "http://github.com/PabloRS98/Helicon/releases/download/v2.1.0/a.exe"
        ));
        assert!(!is_allowed_download_url(
            "https://github.com/PabloRS98/Helicon/releases/download/../other/a.exe"
        ));

        assert!(is_dev_binary_path(Path::new(
            r"C:\src\Helicon\target\debug\mc-desktop.exe"
        )));
        assert!(is_dev_binary_path(Path::new(
            "/home/user/Helicon/target/release/mc-desktop"
        )));
        assert!(!is_dev_binary_path(Path::new(
            r"C:\Users\Pablo\AppData\Local\Programs\Helicon\Helicon.exe"
        )));

        assert_eq!(
            detect_managed_install(Path::new(
                r"C:\Users\Pablo\AppData\Local\Microsoft\WinGet\Packages\PabloRS98.Helicon\Helicon.exe"
            )),
            Some("Winget")
        );
        assert_eq!(
            detect_managed_install(Path::new(
                r"C:\Users\Pablo\scoop\apps\helicon\current\Helicon.exe"
            )),
            Some("Scoop")
        );
        assert_eq!(
            detect_managed_install(Path::new("/opt/homebrew/Cellar/helicon/2.0.1/bin/helicon")),
            Some("Homebrew")
        );
        assert_eq!(
            detect_managed_install(Path::new(
                r"C:\Program Files\WindowsApps\PabloRS98.Helicon\Helicon.exe"
            )),
            Some("Microsoft Store")
        );
        assert_eq!(
            detect_managed_install(Path::new(
                r"C:\Users\Pablo\AppData\Local\Programs\Helicon\Helicon.exe"
            )),
            None
        );
    }

    #[test]
    fn parse_release_json_detects_update_and_checksums() {
        let payload = json!({
            "tag_name": "v2.0.1",
            "html_url": "https://github.com/PabloRS98/Helicon/releases/tag/v2.0.1",
            "body": "Mejoras",
            "assets": [
                {
                    "name": "Helicon_2.0.1_windows_x64.exe",
                    "browser_download_url": "https://github.com/PabloRS98/Helicon/releases/download/v2.0.1/Helicon_2.0.1_windows_x64.exe"
                },
                {
                    "name": "Helicon_2.0.1_windows_x64.msi",
                    "browser_download_url": "https://github.com/PabloRS98/Helicon/releases/download/v2.0.1/Helicon_2.0.1_windows_x64.msi"
                },
                {
                    "name": "Helicon_2.0.1_linux_amd64.AppImage",
                    "browser_download_url": "https://github.com/PabloRS98/Helicon/releases/download/v2.0.1/Helicon_2.0.1_linux_amd64.AppImage"
                },
                {
                    "name": "Helicon_2.0.1_macos_aarch64.dmg",
                    "browser_download_url": "https://github.com/PabloRS98/Helicon/releases/download/v2.0.1/Helicon_2.0.1_macos_aarch64.dmg"
                },
                {
                    "name": "SHA256SUMS.txt",
                    "browser_download_url": "https://github.com/PabloRS98/Helicon/releases/download/v2.0.1/SHA256SUMS.txt"
                }
            ]
        });

        let win = parse_release_json("2.0.0", &payload, "windows").unwrap();
        assert!(win.has_update);
        assert_eq!(
            win.asset_name.as_deref(),
            Some("Helicon_2.0.1_windows_x64.exe")
        );
        assert!(win.checksums_url.is_some());

        let linux = parse_release_json("2.0.0", &payload, "linux").unwrap();
        assert_eq!(
            linux.asset_name.as_deref(),
            Some("Helicon_2.0.1_linux_amd64.AppImage")
        );

        let mac = parse_release_json("2.0.0", &payload, "macos").unwrap();
        assert_eq!(
            mac.asset_name.as_deref(),
            Some("Helicon_2.0.1_macos_aarch64.dmg")
        );

        let same = parse_release_json("2.0.1", &payload, "windows").unwrap();
        assert!(!same.has_update);
    }

    #[test]
    fn parse_wait_pid_variants() {
        assert_eq!(
            parse_wait_pid_arg(&["app.exe".into(), "--wait-pid".into(), "4321".into()]),
            Some(4321)
        );
        assert_eq!(
            parse_wait_pid_arg(&["app.exe".into(), "--wait-pid=99".into()]),
            Some(99)
        );
        assert_eq!(parse_wait_pid_arg(&["app.exe".into()]), None);
    }

    #[test]
    fn atomic_swap_replaces_and_cleans_old() {
        let tmp = tempfile::tempdir().unwrap();
        let cur = tmp.path().join("Helicon.exe");
        let new_f = new_exe_path(&cur);
        fs::write(&cur, b"old-bin").unwrap();
        fs::write(&new_f, b"new-bin").unwrap();

        swap_executable_atomic(&cur, &new_f).unwrap();
        assert_eq!(fs::read(&cur).unwrap(), b"new-bin");
        assert!(old_exe_path(&cur).exists());

        cleanup_old_executable(&cur);
        assert!(!old_exe_path(&cur).exists());
    }
}
