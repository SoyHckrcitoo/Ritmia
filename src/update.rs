//! Auto-actualización desde GitHub Releases de SoyHckrcitoo/Ritmia.
//! Consulta en hilo en segundo plano, descarga el asset de la plataforma,
//! verifica SHA-256 contra checksums.txt y solo entonces instala.
//! Si algo falla, la instalación actual queda intacta.

use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const RELEASES_URL: &str = "https://api.github.com/repos/SoyHckrcitoo/Ritmia/releases/latest";

#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub asset_name: String,
    pub asset_url: String,
    pub checksums_url: Option<String>,
}

#[derive(Clone, Debug)]
pub enum UpdateMsg {
    Checking,
    UpToDate,
    Available(Release),
    Progress(String),
    /// Instalador lanzado: la app debe cerrarse.
    Installing,
    Error(String),
}

pub fn asset_name_for_platform() -> Option<&'static str> {
    #[cfg(all(windows, target_arch = "x86_64"))]
    {
        Some("Ritmia-Setup-Windows-x64.exe")
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        Some("Ritmia-Mac-AppleSilicon.dmg")
    }
    // Mac Intel queda fuera de la v1 por decisión del usuario: sin asset.
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        None
    }
}

/// Compara versiones tipo "v1.2.3" / "1.2.3". Devuelve true si `latest` > `current`.
pub fn is_newer(latest: &str, current: &str) -> bool {
    fn parts(v: &str) -> Vec<u64> {
        v.trim()
            .trim_start_matches('v')
            .split(['.', '-'])
            .map(|p| p.chars().take_while(|c| c.is_ascii_digit()).collect::<String>())
            .map(|p| p.parse().unwrap_or(0))
            .collect()
    }
    let (a, b) = (parts(latest), parts(current));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
        if x != y {
            return x > y;
        }
    }
    false
}

pub fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Busca en checksums.txt la línea del archivo y verifica el hash.
/// Formato esperado: `<sha256>  <nombre>` (admite `*nombre`).
pub fn verify_checksum(data: &[u8], checksums_text: &str, filename: &str) -> Result<(), String> {
    let actual = sha256_hex(data);
    for line in checksums_text.lines() {
        let mut it = line.split_whitespace();
        let (Some(hash), Some(name)) = (it.next(), it.next()) else { continue };
        let name = name.trim_start_matches('*');
        let base = name.rsplit('/').next().unwrap_or(name);
        if base == filename {
            if hash.eq_ignore_ascii_case(&actual) {
                return Ok(());
            }
            return Err(format!(
                "SHA-256 no coincide para {filename} (esperado {hash}, obtenido {actual}). No se instala nada."
            ));
        }
    }
    Err(format!("checksums.txt no contiene {filename}. No se instala nada."))
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(std::time::Duration::from_secs(30))
        .user_agent(&format!("Ritmia/{CURRENT_VERSION}"))
        .build()
}

fn fetch_latest() -> Result<Option<Release>, String> {
    let resp = agent()
        .get(RELEASES_URL)
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("no se pudo consultar GitHub: {e}"))?;
    let json: serde_json::Value = resp.into_json().map_err(|e| format!("respuesta ilegible: {e}"))?;
    let tag = json["tag_name"].as_str().unwrap_or("").to_string();
    if tag.is_empty() || !is_newer(&tag, CURRENT_VERSION) {
        return Ok(None);
    }
    let Some(asset_name) = asset_name_for_platform() else {
        // En Linux solo avisamos de que hay versión nueva.
        return Ok(Some(Release {
            version: tag.trim_start_matches('v').to_string(),
            asset_name: String::new(),
            asset_url: String::new(),
            checksums_url: None,
        }));
    };
    let mut asset_url = None;
    let mut checksums_url = None;
    if let Some(assets) = json["assets"].as_array() {
        for a in assets {
            match a["name"].as_str() {
                Some(n) if n == asset_name => asset_url = a["browser_download_url"].as_str().map(String::from),
                Some("checksums.txt") => checksums_url = a["browser_download_url"].as_str().map(String::from),
                _ => {}
            }
        }
    }
    let asset_url = asset_url.ok_or_else(|| format!("la release {tag} no trae {asset_name}"))?;
    Ok(Some(Release {
        version: tag.trim_start_matches('v').to_string(),
        asset_name: asset_name.to_string(),
        asset_url,
        checksums_url,
    }))
}

/// Lanza la comprobación en segundo plano (no bloquea la UI).
pub fn spawn_check() -> Receiver<UpdateMsg> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let _ = tx.send(UpdateMsg::Checking);
        match fetch_latest() {
            Ok(Some(rel)) => {
                let _ = tx.send(UpdateMsg::Available(rel));
            }
            Ok(None) => {
                let _ = tx.send(UpdateMsg::UpToDate);
            }
            Err(e) => {
                let _ = tx.send(UpdateMsg::Error(e));
            }
        }
    });
    rx
}

fn download(url: &str, tx: &Sender<UpdateMsg>, label: &str) -> Result<Vec<u8>, String> {
    let resp = agent().get(url).call().map_err(|e| format!("descarga de {label} falló: {e}"))?;
    let total: u64 = resp.header("Content-Length").and_then(|v| v.parse().ok()).unwrap_or(0);
    let mut reader = resp.into_reader();
    let mut buf = Vec::new();
    let mut chunk = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut chunk).map_err(|e| format!("descarga interrumpida: {e}"))?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if total > 0 {
            let _ = tx.send(UpdateMsg::Progress(format!(
                "Descargando {label}: {}%",
                buf.len() as u64 * 100 / total
            )));
        }
    }
    Ok(buf)
}

/// Descarga, verifica SHA-256 e instala. En hilo en segundo plano.
pub fn spawn_install(release: Release) -> Receiver<UpdateMsg> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let run = |tx: &Sender<UpdateMsg>| -> Result<(), String> {
            if release.asset_url.is_empty() {
                return Err("no hay instalador automático para esta plataforma: la v1 es Windows x64 y Mac Apple Silicon. Tu instalación queda intacta.".into());
            }
            let checksums_url = release
                .checksums_url
                .clone()
                .ok_or("la release no trae checksums.txt; no se instala sin verificar")?;
            let _ = tx.send(UpdateMsg::Progress(format!("Descargando {}…", release.asset_name)));
            let data = download(&release.asset_url, tx, &release.asset_name)?;
            let _ = tx.send(UpdateMsg::Progress("Verificando SHA-256…".into()));
            let checksums = download(&checksums_url, tx, "checksums.txt")?;
            let checksums_text = String::from_utf8_lossy(&checksums);
            verify_checksum(&data, &checksums_text, &release.asset_name)?;

            let dir = std::env::temp_dir().join("ritmia-update");
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let path: PathBuf = dir.join(&release.asset_name);
            std::fs::write(&path, &data).map_err(|e| e.to_string())?;
            let _ = tx.send(UpdateMsg::Progress("Instalando…".into()));
            install(&path, tx)
        };
        match run(&tx) {
            Ok(()) => {
                let _ = tx.send(UpdateMsg::Installing);
            }
            Err(e) => {
                crate::profile::log_line(&format!("actualización falló: {e}"));
                let _ = tx.send(UpdateMsg::Error(e));
            }
        }
    });
    rx
}

#[cfg(windows)]
fn install(path: &PathBuf, _tx: &Sender<UpdateMsg>) -> Result<(), String> {
    std::process::Command::new(path)
        .args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"])
        .spawn()
        .map_err(|e| format!("no se pudo ejecutar el instalador: {e}"))?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn install(path: &PathBuf, tx: &Sender<UpdateMsg>) -> Result<(), String> {
    use std::process::Command;
    let mount = std::env::temp_dir().join("ritmia-update-mnt");
    let _ = std::fs::create_dir_all(&mount);
    let _ = tx.send(UpdateMsg::Progress("Montando el DMG…".into()));
    let st = Command::new("hdiutil")
        .args(["attach", "-nobrowse", "-mountpoint"])
        .arg(&mount)
        .arg(path)
        .status()
        .map_err(|e| e.to_string())?;
    if !st.success() {
        return Err("hdiutil no pudo montar el DMG".into());
    }
    let result = (|| -> Result<PathBuf, String> {
        let src = mount.join("Ritmia.app");
        if !src.exists() {
            return Err("el DMG no contiene Ritmia.app".into());
        }
        // Destino: el bundle actual si se puede, si no /Applications.
        let dest = current_app_bundle().unwrap_or_else(|| PathBuf::from("/Applications/Ritmia.app"));
        let _ = tx.send(UpdateMsg::Progress(format!("Copiando a {}…", dest.display())));
        let st = Command::new("ditto").arg(&src).arg(&dest).status().map_err(|e| e.to_string())?;
        if !st.success() {
            // Reintento en /Applications.
            let alt = PathBuf::from("/Applications/Ritmia.app");
            let st = Command::new("ditto").arg(&src).arg(&alt).status().map_err(|e| e.to_string())?;
            if !st.success() {
                return Err("no se pudo copiar Ritmia.app (¿permisos?)".into());
            }
            return Ok(alt);
        }
        Ok(dest)
    })();
    let _ = Command::new("hdiutil").args(["detach"]).arg(&mount).status();
    let dest = result?;
    Command::new("open").arg(&dest).spawn().map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn current_app_bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.ancestors()
        .find(|p| p.extension().map(|e| e == "app").unwrap_or(false))
        .map(|p| p.to_path_buf())
}

#[cfg(not(any(windows, target_os = "macos")))]
fn install(_path: &PathBuf, _tx: &Sender<UpdateMsg>) -> Result<(), String> {
    Err("instalación automática no disponible en esta plataforma".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comparacion_de_versiones() {
        assert!(is_newer("v1.0.1", "1.0.0"));
        assert!(is_newer("1.1.0", "1.0.9"));
        assert!(is_newer("v2.0.0", "1.9.9"));
        assert!(!is_newer("v1.0.0", "1.0.0"));
        assert!(!is_newer("v0.9.9", "1.0.0"));
        assert!(!is_newer("1.0", "1.0.0"));
    }

    #[test]
    fn checksum_fixture() {
        // SHA-256 de "ritmia" calculado como fixture fijo.
        let data = b"ritmia";
        let hash = sha256_hex(data);
        let checksums = format!("{hash}  Ritmia-Setup-Windows-x64.exe\n0000  otro.txt\n");
        assert!(verify_checksum(data, &checksums, "Ritmia-Setup-Windows-x64.exe").is_ok());
        // Contenido manipulado: debe fallar.
        assert!(verify_checksum(b"ritmia!", &checksums, "Ritmia-Setup-Windows-x64.exe").is_err());
        // Archivo no listado: debe fallar.
        assert!(verify_checksum(data, &checksums, "Ritmia-Mac-AppleSilicon.dmg").is_err());
        // Formato con * y ruta.
        let checksums2 = format!("{hash} *dist/Ritmia-Mac-AppleSilicon.dmg\n");
        assert!(verify_checksum(data, &checksums2, "Ritmia-Mac-AppleSilicon.dmg").is_ok());
    }
}
