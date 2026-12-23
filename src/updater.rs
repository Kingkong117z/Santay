use crate::config::{app_dir, data_dir};
use reqwest::header::{ACCEPT, USER_AGENT};
use reqwest::Client;
use serde::Deserialize;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const RELEASES_PAGE_URL: &str = "https://github.com/Kingkong117z/Santay/releases";
const LATEST_API_URL: &str = "https://api.github.com/repos/Kingkong117z/Santay/releases/latest";

#[derive(Debug, Clone)]
pub struct UpdateInfo {
    pub has_update: bool,
    pub latest_version: String,
    pub changelog: String,
    pub download_url: String,
    pub html_url: String,
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
    body: Option<String>,
    html_url: Option<String>,
    assets: Option<Vec<GhAsset>>,
}

#[derive(Debug, Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
}

fn parse_version(v: &str) -> Vec<u32> {
    v.trim()
        .trim_start_matches(['v', 'V'])
        .split('.')
        .map(|p| p.parse::<u32>().unwrap_or(0))
        .collect()
}

pub fn is_newer(latest: &str, current: &str) -> bool {
    let l = parse_version(latest);
    let c = parse_version(current);
    let max_len = l.len().max(c.len());
    for i in 0..max_len {
        let lv = *l.get(i).unwrap_or(&0);
        let cv = *c.get(i).unwrap_or(&0);
        if lv > cv {
            return true;
        }
        if lv < cv {
            return false;
        }
    }
    false
}

pub async fn check_latest() -> Result<UpdateInfo, String> {
    let client = Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| format!("Gagal inisialisasi updater: {}", e))?;

    let resp = client
        .get(LATEST_API_URL)
        .header(USER_AGENT, format!("Santay-Updater/{}", CURRENT_VERSION))
        .header(ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("Gagal cek update: {}", e))?;

    if !resp.status().is_success() {
        let code = resp.status().as_u16();
        if code == 404 {
            return Err("Rilis tidak ditemukan (HTTP 404). Pastikan repo GitHub 'Santay' berstatus Public dan sudah memiliki rilis di tab Releases.".to_string());
        }
        return Err(format!("GitHub API HTTP {}", code));
    }

    let rel: GhRelease = resp
        .json()
        .await
        .map_err(|e| format!("Gagal baca JSON rilis: {}", e))?;

    let latest_clean = rel.tag_name.trim_start_matches(['v', 'V']).to_string();
    let has_update = is_newer(&latest_clean, CURRENT_VERSION);
    let download_url = rel
        .assets
        .unwrap_or_default()
        .into_iter()
        .find(|a| a.name.to_lowercase().ends_with(".zip"))
        .map(|a| a.browser_download_url)
        .unwrap_or_default();

    Ok(UpdateInfo {
        has_update,
        latest_version: latest_clean,
        changelog: rel
            .body
            .unwrap_or_else(|| "Tidak ada catatan perubahan.".to_string()),
        download_url,
        html_url: rel
            .html_url
            .unwrap_or_else(|| RELEASES_PAGE_URL.to_string()),
    })
}

pub async fn download_and_extract<F>(url: &str, mut on_progress: F) -> Result<PathBuf, String>
where
    F: FnMut(f32, u64, u64) + Send,
{
    if url.trim().is_empty() {
        return Err("File ZIP rilis tidak ditemukan di GitHub.".to_string());
    }

    let tmp_dir = data_dir().join("update_tmp");
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(&tmp_dir).map_err(|e| format!("Gagal buat folder tmp: {}", e))?;

    let zip_path = tmp_dir.join("update.zip");
    let client = Client::builder()
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|e| format!("Gagal buat client download: {}", e))?;

    let mut resp = client
        .get(url)
        .header(USER_AGENT, format!("Santay-Updater/{}", CURRENT_VERSION))
        .send()
        .await
        .map_err(|e| format!("Gagal unduh update: {}", e))?;

    if !resp.status().is_success() {
        return Err(format!("Download gagal: HTTP {}", resp.status().as_u16()));
    }

    let total = resp.content_length().unwrap_or(0);
    let mut downloaded: u64 = 0;
    let mut file = fs::File::create(&zip_path)
        .map_err(|e| format!("Gagal simpan zip: {}", e))?;

    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("Koneksi terputus saat unduh: {}", e))?
    {
        file.write_all(&chunk)
            .map_err(|e| format!("Gagal tulis zip: {}", e))?;
        downloaded += chunk.len() as u64;
        let pct = if total > 0 {
            (downloaded as f32 / total as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        on_progress(pct, downloaded, total);
    }
    file.flush().ok();
    drop(file);

    let extract_dir = tmp_dir.join("extracted");
    fs::create_dir_all(&extract_dir)
        .map_err(|e| format!("Gagal buat folder extract: {}", e))?;

    let zfile = fs::File::open(&zip_path)
        .map_err(|e| format!("Gagal buka zip: {}", e))?;
    let mut archive = zip::ZipArchive::new(zfile)
        .map_err(|e| format!("Zip tidak valid: {}", e))?;

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("Gagal baca isi zip: {}", e))?;
        let Some(outpath) = entry.enclosed_name().map(|p| extract_dir.join(p)) else {
            continue;
        };
        if entry.name().ends_with('/') {
            let _ = fs::create_dir_all(&outpath);
        } else {
            if let Some(parent) = outpath.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let mut outfile = fs::File::create(&outpath)
                .map_err(|e| format!("Gagal extract file: {}", e))?;
            std::io::copy(&mut entry, &mut outfile)
                .map_err(|e| format!("Gagal salin file extract: {}", e))?;
        }
    }

    Ok(extract_dir)
}

pub fn launch_apply_script(extract_dir: &PathBuf) -> Result<(), String> {
    let target_dir = app_dir();
    let exe_path = std::env::current_exe()
        .map_err(|e| format!("Gagal deteksi path exe: {}", e))?;
    let script_path = data_dir().join("apply-update.ps1");
    let tmp_dir = data_dir().join("update_tmp");

    let ps = format!(
        r#"$ErrorActionPreference = 'SilentlyContinue'
$pidToWait = {pid}
while (Get-Process -Id $pidToWait -ErrorAction SilentlyContinue) {{
    Start-Sleep -Milliseconds 300
}}
Start-Sleep -Milliseconds 400
$src = '{src}'
$dst = '{dst}'
Get-ChildItem -Path $src -Recurse | ForEach-Object {{
    $rel = $_.FullName.Substring($src.Length).TrimStart('\')
    if ($rel -match '^(data|cache)(\\|$)') {{ return }}
    $target = Join-Path $dst $rel
    if ($_.PSIsContainer) {{
        New-Item -ItemType Directory -Force -Path $target | Out-Null
    }} else {{
        $parent = Split-Path $target -Parent
        if ($parent) {{ New-Item -ItemType Directory -Force -Path $parent | Out-Null }}
        Copy-Item -Path $_.FullName -Destination $target -Force
    }}
}}
Remove-Item -Path '{tmp}' -Recurse -Force
Start-Process -FilePath '{exe}'
"#,
        pid = std::process::id(),
        src = extract_dir.to_string_lossy().replace('\'', "''"),
        dst = target_dir.to_string_lossy().replace('\'', "''"),
        tmp = tmp_dir.to_string_lossy().replace('\'', "''"),
        exe = exe_path.to_string_lossy().replace('\'', "''"),
    );

    fs::write(&script_path, ps)
        .map_err(|e| format!("Gagal tulis script update: {}", e))?;

    Command::new("powershell")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-WindowStyle",
            "Hidden",
            "-File",
            &script_path.to_string_lossy(),
        ])
        .spawn()
        .map_err(|e| format!("Gagal jalankan script update: {}", e))?;

    Ok(())
}

pub fn open_url(url: &str) {
    let _ = Command::new("rundll32")
        .args(["url.dll,FileProtocolHandler", url])
        .spawn();
}


