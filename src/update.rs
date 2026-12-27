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

/// Nombres de asset de la release: son contrato con la auto-actualización
/// (la v1 de Mac ya instalada busca el dmg exacto) y no se cambian.
pub const ASSET_WINDOWS_ZIP: &str = "Ritmia-Windows-x64-portable.zip";
pub const ASSET_MAC_DMG: &str = "Ritmia-Mac-AppleSilicon.dmg";

/// Asset según sistema/arquitectura. Windows x64: zip portable (desde la
/// v2 no hay setup; la v1 de Windows buscaba el setup y esa ruta ya no
/// existe en releases nuevas). Mac Apple Silicon: dmg. Mac Intel: sin
/// asset, excluido por decisión del usuario.
pub fn asset_name_for(os: &str, arch: &str) -> Option<&'static str> {
    match (os, arch) {
        ("windows", "x86_64") => Some(ASSET_WINDOWS_ZIP),
        ("macos", "aarch64") => Some(ASSET_MAC_DMG),
        _ => None,
    }
}

pub fn asset_name_for_platform() -> Option<&'static str> {
    asset_name_for(std::env::consts::OS, std::env::consts::ARCH)
}

/// Escapa una ruta para meterla entre comillas simples de PowerShell.
#[cfg(any(windows, test))]
fn ps_quote(path: &std::path::Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', "''"))
}

/// Script PowerShell que espera a que Ritmia se cierre, sustituye el
/// ejecutable por el nuevo (con copia .old de respaldo) y lo relanza.
/// Si la copia falla, restaura el anterior y lo abre.
#[cfg(any(windows, test))]
fn windows_replace_script(pid: u32, new_exe: &std::path::Path, current_exe: &std::path::Path) -> String {
    let mut out = String::new();
    out.push_str("$ErrorActionPreference = 'Stop'
");
    out.push_str(&format!("try {{ Wait-Process -Id {pid} -Timeout 60 }} catch {{}}
"));
    out.push_str("Start-Sleep -Milliseconds 400
");
    out.push_str(&format!("$new = {}
", ps_quote(new_exe)));
    out.push_str(&format!("$dest = {}
", ps_quote(current_exe)));
    out.push_str("$backup = $dest + '.old'
");
    out.push_str("try {
");
    out.push_str("  Copy-Item -LiteralPath $dest -Destination $backup -Force
");
    out.push_str("  Copy-Item -LiteralPath $new -Destination $dest -Force
");
    out.push_str("  Remove-Item -LiteralPath $backup -Force -ErrorAction SilentlyContinue
");
    out.push_str("} catch {
");
    out.push_str("  if (Test-Path -LiteralPath $backup) { Copy-Item -LiteralPath $backup -Destination $dest -Force -ErrorAction SilentlyContinue }
");
    out.push_str("}
");
    out.push_str("Start-Process -FilePath $dest
");
    out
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
                return Err("no hay actualización automática para esta plataforma: Ritmia es Windows x64 (zip portable) y Mac Apple Silicon (dmg). Tu instalación queda intacta.".into());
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

/// Windows: el asset es el zip portable. Se extrae con Expand-Archive
/// (viene con Windows 10/11), se comprueba que trae Ritmia.exe y un
/// script auxiliar sustituye el ejecutable actual cuando la app se
/// cierre, con copia de respaldo y relanzamiento. Si la extracción
/// falla, no se toca nada y se avisa para hacerlo a mano.
#[cfg(windows)]
fn install(path: &PathBuf, tx: &Sender<UpdateMsg>) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let dir = path.parent().ok_or("ruta de actualización no válida")?.to_path_buf();
    let extracted = dir.join("extraido");
    let _ = std::fs::remove_dir_all(&extracted);
    std::fs::create_dir_all(&extracted).map_err(|e| e.to_string())?;
    let _ = tx.send(UpdateMsg::Progress("Extrayendo el zip portable…".into()));
    let cmd = format!(
        "Expand-Archive -LiteralPath {} -DestinationPath {} -Force",
        ps_quote(path),
        ps_quote(&extracted)
    );
    let st = Command::new("powershell")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &cmd])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|e| format!("no se pudo extraer el zip: {e}"))?;
    let new_exe = extracted.join("Ritmia.exe");
    if !st.success() || !new_exe.exists() {
        return Err(format!(
            "no se pudo extraer Ritmia.exe del zip. Descarga {} desde la web y sustituye tu Ritmia.exe a mano; tu instalación queda intacta.",
            ASSET_WINDOWS_ZIP
        ));
    }
    let current_exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let script_path = dir.join("actualizar-ritmia.ps1");
    let script = windows_replace_script(std::process::id(), &new_exe, &current_exe);
    std::fs::write(&script_path, script).map_err(|e| e.to_string())?;
    let _ = tx.send(UpdateMsg::Progress("Sustituyendo Ritmia.exe y reiniciando…".into()));
    Command::new("powershell")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script_path)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("no se pudo lanzar el actualizador: {e}"))?;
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
        let checksums = format!("{hash}  Ritmia-Windows-x64-portable.zip\n0000  otro.txt\n");
        assert!(verify_checksum(data, &checksums, "Ritmia-Windows-x64-portable.zip").is_ok());
        // Contenido manipulado: debe fallar.
        assert!(verify_checksum(b"ritmia!", &checksums, "Ritmia-Windows-x64-portable.zip").is_err());
        // Archivo no listado: debe fallar.
        assert!(verify_checksum(data, &checksums, "Ritmia-Mac-AppleSilicon.dmg").is_err());
        // Formato con * y ruta.
        let checksums2 = format!("{hash} *dist/Ritmia-Mac-AppleSilicon.dmg\n");
        assert!(verify_checksum(data, &checksums2, "Ritmia-Mac-AppleSilicon.dmg").is_ok());
    }

    #[test]
    fn asset_por_plataforma() {
        // Contrato de la release: Windows zip portable, Mac Silicon dmg.
        assert_eq!(asset_name_for("windows", "x86_64"), Some("Ritmia-Windows-x64-portable.zip"));
        assert_eq!(asset_name_for("macos", "aarch64"), Some("Ritmia-Mac-AppleSilicon.dmg"));
        // Mac Intel y el resto: sin asset.
        assert_eq!(asset_name_for("macos", "x86_64"), None);
        assert_eq!(asset_name_for("linux", "x86_64"), None);
        assert_eq!(asset_name_for("windows", "aarch64"), None);
    }

    #[test]
    fn checksums_con_dmg_y_zip() {
        // checksums.txt final de la release: una línea por asset.
        let dmg = b"dmg-de-prueba";
        let zip = b"zip-de-prueba";
        let checksums = format!(
            "{}  Ritmia-Mac-AppleSilicon.dmg\n{}  Ritmia-Windows-x64-portable.zip\n",
            sha256_hex(dmg),
            sha256_hex(zip)
        );
        assert!(verify_checksum(dmg, &checksums, ASSET_MAC_DMG).is_ok());
        assert!(verify_checksum(zip, &checksums, ASSET_WINDOWS_ZIP).is_ok());
        // Cruzados: deben fallar.
        assert!(verify_checksum(dmg, &checksums, ASSET_WINDOWS_ZIP).is_err());
        assert!(verify_checksum(zip, &checksums, ASSET_MAC_DMG).is_err());
    }

    #[test]
    fn script_reemplazo_windows() {
        let script = windows_replace_script(
            4242,
            std::path::Path::new("C:\\Temp\\ritmia-update\\extraido\\Ritmia.exe"),
            std::path::Path::new("C:\\Users\\O'Brien\\Ritmia\\Ritmia.exe"),
        );
        assert!(script.contains("Wait-Process -Id 4242"));
        assert!(script.contains("'C:\\Temp\\ritmia-update\\extraido\\Ritmia.exe'"));
        // Comilla simple del usuario escapada al estilo PowerShell.
        assert!(script.contains("O''Brien"));
        assert!(script.contains(".old"));
        assert!(script.contains("Start-Process -FilePath $dest"));
    }
}
