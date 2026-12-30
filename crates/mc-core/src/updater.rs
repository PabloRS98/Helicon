use chrono::Utc;
use rusqlite::backup::Backup;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const GITHUB_OWNER: &str = "PabloRS98";
pub const GITHUB_REPO: &str = "Helicon";
pub const GITHUB_RELEASES_PAGE_URL: &str = "https://github.com/PabloRS98/Helicon/releases";
pub const GITHUB_UPDATER_ENDPOINT: &str =
    "https://github.com/PabloRS98/Helicon/releases/latest/download/latest.json";
pub const PRE_UPDATE_MANIFEST_FILENAME: &str = "pre-update-latest.json";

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

/// Información ligera de una actualización detectada por el actualizador oficial firmado de Tauri v2.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub has_update: bool,
    pub release_url: String,
    pub release_notes: Option<String>,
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

/// Registro de la última copia de seguridad creada justo antes de actualizar.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PreUpdateBackupInfo {
    pub previous_version: String,
    pub target_version: Option<String>,
    pub created_at: String,
    pub backup_dir: PathBuf,
    pub db_file: PathBuf,
    pub covers_copied: usize,
    pub bootstrap_copied: bool,
}

fn check_sqlite_integrity(path: &Path) -> Result<(), String> {
    let conn = Connection::open(path)
        .map_err(|e| format!("No se pudo abrir la base de datos {}: {e}", path.display()))?;
    let res: String = conn
        .query_row("PRAGMA integrity_check;", [], |r| r.get(0))
        .map_err(|e| format!("Error comprobando integridad SQLite: {e}"))?;
    if res.eq_ignore_ascii_case("ok") {
        Ok(())
    } else {
        Err(format!("La comprobación de integridad falló: {res}"))
    }
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<usize, String> {
    if !src.exists() {
        return Ok(0);
    }
    fs::create_dir_all(dst).map_err(|e| format!("No se pudo crear {}: {e}", dst.display()))?;
    let mut count = 0usize;
    let entries =
        fs::read_dir(src).map_err(|e| format!("No se pudo leer {}: {e}", src.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("Error leyendo entrada de directorio: {e}"))?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let ft = entry
            .file_type()
            .map_err(|e| format!("Error consultando tipo de {}: {e}", from.display()))?;
        if ft.is_dir() {
            count += copy_dir_recursive(&from, &to)?;
        } else if ft.is_file() {
            fs::copy(&from, &to).map_err(|e| {
                format!(
                    "No se pudo copiar {} a {}: {e}",
                    from.display(),
                    to.display()
                )
            })?;
            count += 1;
        }
    }
    Ok(count)
}

fn is_path_inside(candidate: &Path, parent: &Path) -> bool {
    let c = fs::canonicalize(candidate).unwrap_or_else(|_| candidate.to_path_buf());
    let p = fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
    c.starts_with(&p)
}

fn sqlite_online_backup(src_db: &Path, dst_db: &Path) -> Result<(), String> {
    let src = Connection::open(src_db)
        .map_err(|e| format!("No se pudo abrir la BD origen {}: {e}", src_db.display()))?;
    let mut dst = Connection::open(dst_db)
        .map_err(|e| format!("No se pudo crear la BD de copia {}: {e}", dst_db.display()))?;
    {
        let backup = Backup::new(&src, &mut dst)
            .map_err(|e| format!("No se pudo iniciar la copia SQLite: {e}"))?;
        backup
            .run_to_completion(64, Duration::from_millis(5), None)
            .map_err(|e| format!("Falló la copia de seguridad SQLite: {e}"))?;
    }
    drop(dst);
    check_sqlite_integrity(dst_db)?;
    Ok(())
}

/// Crea una copia completa de los datos (SQLite online backup + portadas + bootstrap.toml)
/// **fuera de la carpeta del programa** antes de actualizar.
/// Si cualquier paso falla, elimina la carpeta incompleta y devuelve `Err` para abortar la actualización.
pub fn create_pre_update_backup(
    data_dir: &Path,
    backups_dir: &Path,
    bootstrap_path: Option<&Path>,
    current_version: &str,
    target_version: Option<&str>,
    program_dir: Option<&Path>,
) -> Result<PreUpdateBackupInfo, String> {
    if let Some(exe_dir) = program_dir {
        if is_path_inside(backups_dir, exe_dir) {
            return Err(format!(
                "La carpeta de copias ({}) está dentro de la carpeta del programa ({}). Actualización cancelada por seguridad.",
                backups_dir.display(),
                exe_dir.display()
            ));
        }
    }

    let src_db = data_dir.join("media.db");
    if !src_db.exists() {
        return Err(format!(
            "No se encontró la base de datos en {}. Actualización cancelada para proteger tus datos.",
            src_db.display()
        ));
    }

    fs::create_dir_all(backups_dir).map_err(|e| {
        format!(
            "No se pudo crear la carpeta de copias {}: {e}",
            backups_dir.display()
        )
    })?;

    let now = Utc::now();
    let stamp = now.format("%Y%m%d-%H%M%S");
    let clean_ver = current_version
        .trim()
        .trim_start_matches(['v', 'V'])
        .replace(|c: char| !c.is_ascii_alphanumeric() && c != '.', "_");
    let backup_dir = backups_dir.join(format!("pre-update-v{clean_ver}-{stamp}"));
    fs::create_dir_all(&backup_dir).map_err(|e| {
        format!(
            "No se pudo crear la carpeta de la copia {}: {e}",
            backup_dir.display()
        )
    })?;

    let result = (|| -> Result<PreUpdateBackupInfo, String> {
        let db_file = backup_dir.join("media.db");
        sqlite_online_backup(&src_db, &db_file)?;

        let covers_copied =
            copy_dir_recursive(&data_dir.join("covers"), &backup_dir.join("covers"))?;

        let bootstrap_copied = if let Some(bs) = bootstrap_path {
            if bs.exists() {
                fs::copy(bs, backup_dir.join("bootstrap.toml"))
                    .map_err(|e| format!("No se pudo copiar bootstrap.toml: {e}"))?;
                true
            } else {
                false
            }
        } else {
            false
        };

        let info = PreUpdateBackupInfo {
            previous_version: current_version.trim_start_matches(['v', 'V']).to_string(),
            target_version: target_version.map(|v| v.trim_start_matches(['v', 'V']).to_string()),
            created_at: now.to_rfc3339(),
            backup_dir: backup_dir.clone(),
            db_file,
            covers_copied,
            bootstrap_copied,
        };

        let json = serde_json::to_string_pretty(&info)
            .map_err(|e| format!("No se pudo serializar los metadatos de copia: {e}"))?;
        fs::write(backup_dir.join("metadata.json"), &json)
            .map_err(|e| format!("No se pudo guardar metadata.json de la copia: {e}"))?;

        let manifest_tmp = backups_dir.join(format!("{PRE_UPDATE_MANIFEST_FILENAME}.tmp"));
        let manifest = backups_dir.join(PRE_UPDATE_MANIFEST_FILENAME);
        fs::write(&manifest_tmp, &json)
            .map_err(|e| format!("No se pudo escribir el registro de copia: {e}"))?;
        fs::rename(&manifest_tmp, &manifest)
            .map_err(|e| format!("No se pudo finalizar el registro de copia: {e}"))?;

        Ok(info)
    })();

    if result.is_err() {
        let _ = fs::remove_dir_all(&backup_dir);
    }

    result
}

/// Lee la información de la última copia previa a una actualización, si existe y su BD está presente.
pub fn latest_pre_update_backup(backups_dir: &Path) -> Option<PreUpdateBackupInfo> {
    let manifest = backups_dir.join(PRE_UPDATE_MANIFEST_FILENAME);
    let raw = fs::read_to_string(manifest).ok()?;
    let info: PreUpdateBackupInfo = serde_json::from_str(&raw).ok()?;
    if !info.db_file.exists() {
        return None;
    }
    Some(info)
}

/// Restaura la última copia previa a una actualización (BD sin replay de WAL, portadas y bootstrap.toml).
/// Guarda antes una copia de seguridad de la BD actual como `before-rollback-<timestamp>.db`.
pub fn restore_pre_update_backup(
    data_dir: &Path,
    backups_dir: &Path,
    bootstrap_path: Option<&Path>,
) -> Result<PreUpdateBackupInfo, String> {
    let info = latest_pre_update_backup(backups_dir)
        .ok_or_else(|| "No se encontró ninguna copia previa a una actualización.".to_string())?;

    check_sqlite_integrity(&info.db_file)?;
    fs::create_dir_all(data_dir).map_err(|e| {
        format!(
            "No se pudo asegurar la carpeta de datos {}: {e}",
            data_dir.display()
        )
    })?;

    let target_db = data_dir.join("media.db");
    if target_db.exists() {
        let safety_stamp = Utc::now().format("%Y%m%d-%H%M%S");
        let safety_path = backups_dir.join(format!("before-rollback-{safety_stamp}.db"));
        let _ = sqlite_online_backup(&target_db, &safety_path);
    }

    // Evita la trampa WAL: eliminar -wal y -shm antes de sustituir media.db.
    for suffix in ["-wal", "-shm"] {
        let p = data_dir.join(format!("media.db{suffix}"));
        if p.exists() {
            fs::remove_file(&p).map_err(|e| format!("No se pudo eliminar {}: {e}", p.display()))?;
        }
    }

    fs::copy(&info.db_file, &target_db)
        .map_err(|e| format!("No se pudo restaurar media.db: {e}"))?;
    check_sqlite_integrity(&target_db)?;

    let backup_covers = info.backup_dir.join("covers");
    if backup_covers.exists() {
        let _ = copy_dir_recursive(&backup_covers, &data_dir.join("covers"))?;
    }

    if let Some(bs) = bootstrap_path {
        let backup_bs = info.backup_dir.join("bootstrap.toml");
        if backup_bs.exists() {
            if let Some(parent) = bs.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("No se pudo crear carpeta de configuración: {e}"))?;
            }
            fs::copy(&backup_bs, bs)
                .map_err(|e| format!("No se pudo restaurar bootstrap.toml: {e}"))?;
        }
    }

    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn dev_and_managed_install_guards() {
        assert!(is_dev_binary_path(Path::new(
            r"C:\src\Helicon\target\debug\mc-desktop.exe"
        )));
        assert!(is_dev_binary_path(Path::new(
            "/home/user/Helicon/target/release/mc-desktop"
        )));
        assert!(!is_dev_binary_path(Path::new(
            r"C:\Users\User\AppData\Local\Programs\Helicon\mc-desktop.exe"
        )));
        assert_eq!(
            detect_managed_install(Path::new(
                r"C:\Users\User\AppData\Local\Microsoft\WinGet\Packages\PabloRS98.Helicon\mc-desktop.exe"
            )),
            Some("Winget")
        );
        assert_eq!(
            detect_managed_install(Path::new(
                r"C:\Users\User\scoop\apps\helicon\current\mc-desktop.exe"
            )),
            Some("Scoop")
        );
        assert_eq!(
            detect_managed_install(Path::new("/opt/homebrew/Cellar/helicon/2.0.2/bin/helicon")),
            Some("Homebrew")
        );
        assert_eq!(
            detect_managed_install(Path::new(
                r"C:\Program Files\WindowsApps\PabloRS98.Helicon\mc-desktop.exe"
            )),
            Some("Microsoft Store")
        );
        assert_eq!(
            detect_managed_install(Path::new(
                r"C:\Users\User\AppData\Local\Helicon\mc-desktop.exe"
            )),
            None
        );
    }

    #[test]
    fn pre_update_backup_and_rollback_preserve_data_and_reject_program_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let prog_dir = tmp.path().join("program");
        let data_dir = tmp.path().join("data");
        let backups_dir = data_dir.join("backups");
        let bs_path = tmp.path().join("config").join("bootstrap.toml");

        fs::create_dir_all(&prog_dir).unwrap();
        fs::create_dir_all(data_dir.join("covers")).unwrap();
        fs::create_dir_all(bs_path.parent().unwrap()).unwrap();

        // Rechaza guardar copias dentro de la carpeta del programa.
        let inside_err = create_pre_update_backup(
            &data_dir,
            &prog_dir.join("backups"),
            Some(&bs_path),
            "2.0.2",
            Some("2.0.3"),
            Some(&prog_dir),
        );
        assert!(inside_err.is_err());

        // Crea BD en modo WAL + portada + bootstrap.toml de prueba.
        let db_path = data_dir.join("media.db");
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE items (id INTEGER PRIMARY KEY, title TEXT NOT NULL);
             INSERT INTO items (title) VALUES ('Obra original');",
        )
        .unwrap();
        fs::write(data_dir.join("covers").join("a.webp"), b"cover-v1").unwrap();
        fs::write(&bs_path, b"minimize_to_tray = true\n").unwrap();

        let info = create_pre_update_backup(
            &data_dir,
            &backups_dir,
            Some(&bs_path),
            "2.0.2",
            Some("2.0.3"),
            Some(&prog_dir),
        )
        .expect("backup must succeed");

        assert_eq!(info.previous_version, "2.0.2");
        assert_eq!(info.target_version.as_deref(), Some("2.0.3"));
        assert_eq!(info.covers_copied, 1);
        assert!(info.bootstrap_copied);
        assert!(latest_pre_update_backup(&backups_dir).is_some());

        // Simula cambios tras actualizar (nueva fila en WAL + bootstrap modificado).
        conn.execute("INSERT INTO items (title) VALUES ('Obra tras update')", [])
            .unwrap();
        drop(conn);
        fs::write(&bs_path, b"minimize_to_tray = false\n").unwrap();

        // Restaura la copia previa y verifica que vuelve exactamente a los datos originales.
        let restored = restore_pre_update_backup(&data_dir, &backups_dir, Some(&bs_path))
            .expect("restore must succeed");
        assert_eq!(restored.previous_version, "2.0.2");

        let conn_after = Connection::open(&db_path).unwrap();
        let titles: Vec<String> = conn_after
            .prepare("SELECT title FROM items ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(titles, vec!["Obra original"]);
        assert_eq!(
            fs::read_to_string(&bs_path).unwrap(),
            "minimize_to_tray = true\n"
        );
    }

    #[test]
    fn pre_update_backup_fails_closed_when_db_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("empty_data");
        let backups_dir = tmp.path().join("backups");
        fs::create_dir_all(&data_dir).unwrap();

        let err =
            create_pre_update_backup(&data_dir, &backups_dir, None, "2.0.2", Some("2.0.3"), None);
        assert!(err.is_err());
        assert!(latest_pre_update_backup(&backups_dir).is_none());
    }
}
