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

/// Bytes del .ps1 con BOM UTF-8: PowerShell 5.1 lee los .ps1 sin BOM
/// como ANSI y una ruta con acentos/ñ saldría corrupta (copia fallida).
#[cfg(any(windows, test))]
fn ps_script_bytes(script: &str) -> Vec<u8> {
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend_from_slice(script.as_bytes());
    bytes
}

/// Ritmia.exe en el zip extraído: en la raíz o dentro de una subcarpeta
/// (el zip portable se sube a mano y puede venir con carpeta).
#[cfg(any(windows, test))]
fn find_extracted_exe(extracted: &std::path::Path) -> Option<PathBuf> {
    let root = extracted.join("Ritmia.exe");
    if root.is_file() {
        return Some(root);
    }
    let entries = std::fs::read_dir(extracted).ok()?;
    for entry in entries.flatten() {
        let candidate = entry.path().join("Ritmia.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Comando que espera a que esta instancia se cierre y solo entonces
/// abre la app actualizada. Sin la espera, `open` trae al frente la
/// instancia vieja (mismo bundle) y al cerrarse ella no reabre nada.
/// Devuelve (programa, argumentos con $1 aún por rellenar con el destino).
#[cfg(any(target_os = "macos", test))]
fn mac_relaunch_command(pid: u32) -> (&'static str, Vec<String>) {
    (
        "/bin/sh",
        vec![
            "-c".into(),
            "n=0; while kill -0 \"$2\" 2>/dev/null && [ $n -lt 150 ]; do sleep 0.2; n=$((n+1)); done; exec /usr/bin/open \"$1\"".into(),
            "ritmia-relaunch".into(),
            String::new(),
            pid.to_string(),
        ],
    )
}


/// Compara versiones tipo "v1.2.3" / "1.2.3". Devuelve true si `latest` > `current`.
pub fn is_newer(latest: &str, current: &str) -> bool {
    fn parts(v: &str) -> Vec<u64> {
        v.trim()
            .trim_start_matches(['v', 'V'])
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
    // Un BOM inicial (p. ej. checksums generado con PowerShell) no debe
    // romper la primera línea.
    let checksums_text = checksums_text.trim_start_matches('\u{feff}');
    let mut seen = false;
    for line in checksums_text.lines() {
        let mut it = line.split_whitespace();
        let (Some(hash), Some(name)) = (it.next(), it.next()) else { continue };
        let name = name.trim_start_matches('*');
        let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
        if base == filename {
            seen = true;
            if hash.eq_ignore_ascii_case(&actual) {
                return Ok(());
            }
            // Si hay líneas repetidas (release republicada), vale la que
            // coincida; solo es error si ninguna coincide.
        }
    }
    if seen {
        Err(format!(
            "SHA-256 no coincide para {filename}. No se instala nada; tu versión actual queda intacta."
        ))
    } else {
        Err(format!("checksums.txt no contiene {filename}. No se instala nada."))
    }
}

/// Agente para la consulta pequeña (JSON de la release): timeout global.
fn agent_check() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(std::time::Duration::from_secs(30))
        .user_agent(&format!("Ritmia/{CURRENT_VERSION}"))
        .build()
}

/// Agente para descargar el asset. OJO: `timeout()` de ureq es global e
/// incluye leer el cuerpo; con 30 s el dmg/zip fallaba siempre en
/// conexiones lentas. Aquí solo se corta si la conexión se atasca
/// (connect/read), y el plazo total lo pone `download`.
fn agent_download() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(15))
        .timeout_read(std::time::Duration::from_secs(30))
        .timeout_write(std::time::Duration::from_secs(30))
        .user_agent(&format!("Ritmia/{CURRENT_VERSION}"))
        .build()
}

/// Mensaje en español para un fallo de red/HTTP; el detalle crudo (en
/// inglés) va al log, nunca a la pantalla.
fn network_error_es(context: &str, e: &ureq::Error) -> String {
    crate::profile::log_line(&format!("actualización: {context}: {e}"));
    match e {
        ureq::Error::Status(403 | 429, _) => format!(
            "{context}: GitHub ha limitado las consultas por un rato. Prueba de nuevo en unos minutos."
        ),
        ureq::Error::Status(404, _) => {
            format!("{context}: no se encontró la última versión en GitHub.")
        }
        ureq::Error::Status(code, _) => {
            format!("{context}: GitHub respondió con un error ({code}). Prueba de nuevo más tarde.")
        }
        ureq::Error::Transport(_) => format!(
            "{context}: sin conexión o la red falló. Revisa tu internet y vuelve a intentarlo."
        ),
    }
}

fn io_error_es(context: &str, e: &std::io::Error) -> String {
    crate::profile::log_line(&format!("actualización: {context}: {e}"));
    match e.kind() {
        std::io::ErrorKind::PermissionDenied => {
            format!("{context}: sin permisos para escribir. Tu instalación queda intacta.")
        }
        std::io::ErrorKind::StorageFull => {
            format!("{context}: no queda espacio en el disco. Tu instalación queda intacta.")
        }
        _ => format!("{context}. Tu instalación queda intacta."),
    }
}

/// Interpreta el JSON de releases/latest. Puro y testeable.
fn parse_release(
    json: &serde_json::Value,
    current: &str,
    asset_name: Option<&str>,
) -> Result<Option<Release>, String> {
    let tag = json["tag_name"].as_str().unwrap_or("").trim().to_string();
    if tag.is_empty() || !is_newer(&tag, current) {
        return Ok(None);
    }
    let version = tag.trim_start_matches(['v', 'V']).to_string();
    let Some(asset_name) = asset_name else {
        // En Linux solo avisamos de que hay versión nueva.
        return Ok(Some(Release {
            version,
            asset_name: String::new(),
            asset_url: String::new(),
            checksums_url: None,
        }));
    };
    let mut asset_url = None;
    let mut checksums_url = None;
    if let Some(assets) = json["assets"].as_array() {
        for a in assets {
            let url = a["browser_download_url"]
                .as_str()
                .filter(|u| u.starts_with("https://"))
                .map(String::from);
            match a["name"].as_str() {
                Some(n) if n == asset_name => asset_url = url,
                Some("checksums.txt") => checksums_url = url,
                _ => {}
            }
        }
    }
    // La release se publica por partes (primero el dmg, luego el zip):
    // si aún falta el asset de esta plataforma, no es un error del
    // usuario, es que todavía se está publicando.
    let asset_url = asset_url.ok_or_else(|| {
        format!(
            "La versión {version} todavía se está publicando para tu plataforma ({asset_name}). Prueba de nuevo en unos minutos."
        )
    })?;
    Ok(Some(Release {
        version,
        asset_name: asset_name.to_string(),
        asset_url,
        checksums_url,
    }))
}

fn fetch_latest() -> Result<Option<Release>, String> {
    let resp = agent_check()
        .get(RELEASES_URL)
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| network_error_es("No se pudo consultar la actualización", &e))?;
    let json: serde_json::Value = resp.into_json().map_err(|e| {
        crate::profile::log_line(&format!("actualización: respuesta ilegible: {e}"));
        "GitHub devolvió una respuesta ilegible. Prueba de nuevo más tarde.".to_string()
    })?;
    parse_release(&json, CURRENT_VERSION, asset_name_for_platform())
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

/// Tope de descarga del asset (el binario ronda 11 MB; 256 MB sobra) y
/// de checksums.txt. Sin tope, un asset corrupto/enorme agota la memoria.
/// Sufijo único por intento: dos actualizaciones en el mismo proceso
/// (doble clic) no comparten carpeta temporal ni montaje.
fn unique_suffix() -> String {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{}-{n}", std::process::id())
}

const MAX_ASSET_BYTES: usize = 256 * 1024 * 1024;
const MAX_CHECKSUMS_BYTES: usize = 1024 * 1024;

fn download(
    url: &str,
    tx: &Sender<UpdateMsg>,
    label: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    let resp = agent_download()
        .get(url)
        .call()
        .map_err(|e| network_error_es(&format!("La descarga de {label} falló"), &e))?;
    let total: u64 = resp.header("Content-Length").and_then(|v| v.parse().ok()).unwrap_or(0);
    if total > max_bytes as u64 {
        return Err(format!(
            "La descarga de {label} es demasiado grande y se ha cancelado. Tu instalación queda intacta."
        ));
    }
    let mut reader = resp.into_reader();
    let mut buf = Vec::new();
    let mut chunk = [0u8; 64 * 1024];
    // Plazo total generoso: una conexión lenta puede tardar minutos,
    // pero no debe colgar la actualización para siempre.
    let started = std::time::Instant::now();
    let mut last_pct = u64::MAX;
    loop {
        if started.elapsed() > std::time::Duration::from_secs(15 * 60) {
            return Err(format!(
                "La descarga de {label} tardó demasiado y se ha cancelado. Tu instalación queda intacta."
            ));
        }
        let n = reader.read(&mut chunk).map_err(|e| {
            crate::profile::log_line(&format!("actualización: descarga interrumpida: {e}"));
            format!(
                "La descarga de {label} se interrumpió (revisa tu conexión). Tu instalación queda intacta."
            )
        })?;
        if n == 0 {
            break;
        }
        if buf.len() + n > max_bytes {
            return Err(format!(
                "La descarga de {label} es demasiado grande y se ha cancelado. Tu instalación queda intacta."
            ));
        }
        buf.extend_from_slice(&chunk[..n]);
        if total > 0 {
            let pct = (buf.len() as u64 * 100 / total).min(100);
            if pct != last_pct {
                last_pct = pct;
                let _ = tx.send(UpdateMsg::Progress(format!("Descargando {label}: {pct}%")));
            }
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
                return Err("No hay actualización automática para esta plataforma: Ritmia es Windows x64 (zip portable) y Mac Apple Silicon (dmg). Tu instalación queda intacta.".into());
            }
            let checksums_url = release.checksums_url.clone().ok_or(
                "La versión nueva no trae checksums.txt y no se instala sin verificar. Tu instalación queda intacta.",
            )?;
            let _ = tx.send(UpdateMsg::Progress(format!("Descargando {}…", release.asset_name)));
            let data = download(&release.asset_url, tx, &release.asset_name, MAX_ASSET_BYTES)?;
            let _ = tx.send(UpdateMsg::Progress("Verificando SHA-256…".into()));
            let checksums = download(&checksums_url, tx, "checksums.txt", MAX_CHECKSUMS_BYTES)?;
            let checksums_text = String::from_utf8_lossy(&checksums);
            verify_checksum(&data, &checksums_text, &release.asset_name)?;

            // Carpeta por proceso: dos instancias actualizando a la vez
            // no se pisan el archivo descargado.
            let dir = std::env::temp_dir().join(format!("ritmia-update-{}", unique_suffix()));
            std::fs::create_dir_all(&dir)
                .map_err(|e| io_error_es("No se pudo preparar la actualización", &e))?;
            let path: PathBuf = dir.join(&release.asset_name);
            std::fs::write(&path, &data)
                .map_err(|e| io_error_es("No se pudo guardar la descarga", &e))?;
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
    let dir = path
        .parent()
        .ok_or("La ruta de actualización no es válida. Tu instalación queda intacta.")?
        .to_path_buf();
    let extracted = dir.join("extraido");
    let _ = std::fs::remove_dir_all(&extracted);
    std::fs::create_dir_all(&extracted)
        .map_err(|e| io_error_es("No se pudo preparar la extracción", &e))?;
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
        .map_err(|e| io_error_es("No se pudo extraer el zip", &e))?;
    let new_exe = if st.success() { find_extracted_exe(&extracted) } else { None };
    let Some(new_exe) = new_exe else {
        return Err(format!(
            "No se pudo extraer Ritmia.exe del zip. Descarga {} desde la web y sustituye tu Ritmia.exe a mano; tu instalación queda intacta.",
            ASSET_WINDOWS_ZIP
        ));
    };
    let current_exe = std::env::current_exe()
        .map_err(|e| io_error_es("No se pudo localizar tu Ritmia.exe actual", &e))?;
    let script_path = dir.join("actualizar-ritmia.ps1");
    let script = windows_replace_script(std::process::id(), &new_exe, &current_exe);
    std::fs::write(&script_path, ps_script_bytes(&script))
        .map_err(|e| io_error_es("No se pudo preparar el actualizador", &e))?;
    let _ = tx.send(UpdateMsg::Progress("Sustituyendo Ritmia.exe y reiniciando…".into()));
    Command::new("powershell")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script_path)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| io_error_es("No se pudo lanzar el actualizador", &e))?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn install(path: &PathBuf, tx: &Sender<UpdateMsg>) -> Result<(), String> {
    use std::process::Command;
    // Punto de montaje único por proceso: un montaje anterior colgado
    // (cierre brusco) no debe bloquear todas las actualizaciones futuras.
    let mount = std::env::temp_dir().join(format!("ritmia-update-mnt-{}", unique_suffix()));
    let _ = Command::new("hdiutil").args(["detach", "-force"]).arg(&mount).status();
    let _ = std::fs::create_dir_all(&mount);
    let _ = tx.send(UpdateMsg::Progress("Montando el DMG…".into()));
    let st = Command::new("hdiutil")
        .args(["attach", "-nobrowse", "-mountpoint"])
        .arg(&mount)
        .arg(path)
        .status()
        .map_err(|e| io_error_es("No se pudo montar el DMG", &e))?;
    if !st.success() {
        return Err(
            "No se pudo montar el DMG de la actualización. Tu instalación queda intacta.".into(),
        );
    }
    let result = (|| -> Result<PathBuf, String> {
        let src = mount.join("Ritmia.app");
        if !src.exists() {
            return Err(
                "El DMG no contiene Ritmia.app. Tu instalación queda intacta.".into(),
            );
        }
        // Destino: el bundle actual si se puede, si no /Applications.
        let dest = current_app_bundle().unwrap_or_else(|| PathBuf::from("/Applications/Ritmia.app"));
        let _ = tx.send(UpdateMsg::Progress(format!("Copiando a {}…", dest.display())));
        match mac_copy_with_backup(&src, &dest) {
            Ok(()) => Ok(dest),
            Err(first) => {
                // Reintento en /Applications si el destino era otro.
                let alt = PathBuf::from("/Applications/Ritmia.app");
                if alt != dest && mac_copy_with_backup(&src, &alt).is_ok() {
                    Ok(alt)
                } else {
                    Err(first)
                }
            }
        }
    })();
    let _ = Command::new("hdiutil").args(["detach"]).arg(&mount).status();
    let dest = result?;
    // Reabrir solo cuando esta instancia se haya cerrado (la UI cierra
    // al recibir Installing); si no, `open` activa la instancia vieja.
    let (program, mut args) = mac_relaunch_command(std::process::id());
    args[3] = dest.display().to_string();
    Command::new(program)
        .args(&args)
        .spawn()
        .map_err(|e| io_error_es("Actualizado, pero no se pudo reabrir Ritmia sola", &e))?;
    Ok(())
}

/// Copia el bundle nuevo sin dejar la instalación a medias: primero a
/// una carpeta temporal hermana, luego intercambio con respaldo del
/// anterior. Si la carpeta destino no es escribible (solo el bundle),
/// cae a la copia directa de siempre.
#[cfg(target_os = "macos")]
fn mac_copy_with_backup(src: &std::path::Path, dest: &std::path::Path) -> Result<(), String> {
    use std::process::Command;
    let suffix = unique_suffix();
    let parent = dest.parent().unwrap_or_else(|| std::path::Path::new("/Applications"));
    let staging = parent.join(format!(".Ritmia.app.nueva-{suffix}"));
    let backup = parent.join(format!(".Ritmia.app.anterior-{suffix}"));
    let _ = std::fs::remove_dir_all(&staging);
    let _ = std::fs::remove_dir_all(&backup);
    let ditto = |from: &std::path::Path, to: &std::path::Path| -> bool {
        Command::new("ditto")
            .arg(from)
            .arg(to)
            .status()
            .map(|st| st.success())
            .unwrap_or(false)
    };
    if !ditto(src, &staging) {
        let _ = std::fs::remove_dir_all(&staging);
        if ditto(src, dest) {
            return Ok(());
        }
        return Err(
            "No se pudo copiar Ritmia.app (¿permisos o espacio?). Tu instalación queda como estaba."
                .into(),
        );
    }
    // Intercambio: anterior -> respaldo, nueva -> destino.
    let had_dest = dest.exists();
    if had_dest && std::fs::rename(dest, &backup).is_err() {
        let _ = std::fs::remove_dir_all(&staging);
        if ditto(src, dest) {
            return Ok(());
        }
        return Err(
            "No se pudo sustituir Ritmia.app (¿permisos?). Tu instalación queda como estaba."
                .into(),
        );
    }
    if std::fs::rename(&staging, dest).is_err() {
        // Restaurar el anterior antes de rendirse.
        if had_dest {
            let _ = std::fs::rename(&backup, dest);
        }
        let _ = std::fs::remove_dir_all(&staging);
        return Err(
            "No se pudo sustituir Ritmia.app. Tu instalación queda como estaba.".into(),
        );
    }
    let _ = std::fs::remove_dir_all(&backup);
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
    Err("La instalación automática no está disponible en esta plataforma.".into())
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
    #[test]
    fn version_con_v_mayuscula_y_checksum_con_bom() {
        assert!(is_newer("V3.1.0", "3.0.0"));
        assert!(!is_newer("V3.0.0", "3.0.0"));
        let data = b"ritmia";
        let hash = sha256_hex(data);
        // BOM al principio y línea repetida con hash viejo: vale la buena.
        let checksums = format!(
            "\u{feff}{}  {}\n{}  {}\n",
            "0".repeat(64),
            ASSET_MAC_DMG,
            hash,
            ASSET_MAC_DMG
        );
        assert!(verify_checksum(data, &checksums, ASSET_MAC_DMG).is_ok());
        // Ninguna línea coincide: error.
        let malas = format!("{}  {}\n", "0".repeat(64), ASSET_MAC_DMG);
        assert!(verify_checksum(data, &malas, ASSET_MAC_DMG).is_err());
    }

    #[test]
    fn parse_release_casos() {
        let json = |tag: &str, assets: serde_json::Value| {
            serde_json::json!({"tag_name": tag, "assets": assets})
        };
        let completo = json(
            "v3.1.0",
            serde_json::json!([
                {"name": ASSET_MAC_DMG, "browser_download_url": "https://example.com/dmg"},
                {"name": "checksums.txt", "browser_download_url": "https://example.com/sums"}
            ]),
        );
        let rel = parse_release(&completo, "3.0.0", Some(ASSET_MAC_DMG)).unwrap().unwrap();
        assert_eq!(rel.version, "3.1.0");
        assert!(rel.checksums_url.is_some());
        // Igual o menor: sin actualización.
        assert!(parse_release(&json("v3.0.0", serde_json::json!([])), "3.0.0", Some(ASSET_MAC_DMG))
            .unwrap()
            .is_none());
        assert!(parse_release(&json("v2.9.9", serde_json::json!([])), "3.0.0", Some(ASSET_MAC_DMG))
            .unwrap()
            .is_none());
        // Asset aún no publicado (release por partes): mensaje claro.
        let err = parse_release(&json("v3.1.0", serde_json::json!([])), "3.0.0", Some(ASSET_WINDOWS_ZIP))
            .unwrap_err();
        assert!(err.contains("todavía se está publicando"), "{err}");
        // URL vacía o no https: como si faltara el asset.
        let mala_url = json(
            "v3.1.0",
            serde_json::json!([{"name": ASSET_MAC_DMG, "browser_download_url": ""}]),
        );
        assert!(parse_release(&mala_url, "3.0.0", Some(ASSET_MAC_DMG)).is_err());
        // Sin checksums: hay release, pero install se negará a instalar.
        let sin_sums = json(
            "v3.1.0",
            serde_json::json!([{"name": ASSET_MAC_DMG, "browser_download_url": "https://example.com/dmg"}]),
        );
        let rel = parse_release(&sin_sums, "3.0.0", Some(ASSET_MAC_DMG)).unwrap().unwrap();
        assert!(rel.checksums_url.is_none());
    }

    #[test]
    fn script_windows_con_bom_y_exe_en_subcarpeta() {
        let bytes = ps_script_bytes("$dest = 'C:\\Users\\José\\Ritmia.exe'");
        assert_eq!(&bytes[..3], &[0xEF, 0xBB, 0xBF]);
        assert!(String::from_utf8_lossy(&bytes).contains("José"));
        let dir = std::env::temp_dir().join(format!("ritmia-exe-test-{}", std::process::id()));
        let sub = dir.join("Ritmia");
        std::fs::create_dir_all(&sub).unwrap();
        assert!(find_extracted_exe(&dir).is_none());
        std::fs::write(sub.join("Ritmia.exe"), b"MZ").unwrap();
        assert_eq!(find_extracted_exe(&dir), Some(sub.join("Ritmia.exe")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn relanzamiento_mac_espera_al_cierre() {
        let (program, args) = mac_relaunch_command(4242);
        assert_eq!(program, "/bin/sh");
        assert!(args[1].contains("kill -0"), "{}", args[1]);
        assert!(args[1].contains("/usr/bin/open"), "{}", args[1]);
        assert_eq!(args[4], "4242");
    }
}
