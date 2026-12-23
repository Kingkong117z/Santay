use crate::config::data_dir;
use serde::Deserialize;
use std::fs;
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::Command;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct AuthCaptureResult {
    pub ok: bool,
    pub site: String,
    pub rule34_user_id: String,
    pub rule34_api_key: String,
    pub cookie_header: String,
    pub user_agent: String,
    pub error: String,
}

const AUTH_SCRIPT: &str = r##"
param(
    [Parameter(Mandatory=$true)][string]$Site,
    [Parameter(Mandatory=$true)][string]$StartUrl,
    [Parameter(Mandatory=$true)][string]$ProfileDir,
    [Parameter(Mandatory=$true)][string]$OutFile,
    [Parameter(Mandatory=$true)][string]$BrowserPath,
    [Parameter(Mandatory=$true)][int]$Port
)

$ErrorActionPreference = 'SilentlyContinue'

function Write-Result($obj) {
    $json = $obj | ConvertTo-Json -Compress -Depth 4
    $enc = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($OutFile, $json, $enc)
}

function Invoke-Cdp($ws, [int]$id, [string]$method, [hashtable]$params) {
    if (-not $params) { $params = @{} }
    $payload = @{ id = $id; method = $method; params = $params } | ConvertTo-Json -Compress -Depth 6
    $bytes = [System.Text.Encoding]::UTF8.GetBytes($payload)
    $seg = New-Object System.ArraySegment[byte](,$bytes)
    $ct = [System.Threading.CancellationToken]::None
    $ws.SendAsync($seg, [System.Net.WebSockets.WebSocketMessageType]::Text, $true, $ct).Wait()

    $ms = New-Object System.IO.MemoryStream
    $buf = New-Object byte[] 65536
    while ($true) {
        $rseg = New-Object System.ArraySegment[byte](,$buf)
        $res = $ws.ReceiveAsync($rseg, $ct).Result
        if ($res.MessageType -eq [System.Net.WebSockets.WebSocketMessageType]::Close) { return $null }
        $ms.Write($buf, 0, $res.Count)
        if ($res.EndOfMessage) {
            $txt = [System.Text.Encoding]::UTF8.GetString($ms.ToArray())
            $ms.SetLength(0)
            $obj = $txt | ConvertFrom-Json
            if ($obj.id -eq $id) { return $obj }
        }
    }
}

New-Item -ItemType Directory -Force -Path $ProfileDir | Out-Null

$edgeArgs = @(
    "--app=$StartUrl",
    "--user-data-dir=`"$ProfileDir`"",
    "--remote-debugging-port=$Port",
    "--remote-allow-origins=*",
    "--no-first-run",
    "--no-default-browser-check",
    "--window-size=980,760"
)

Start-Process -FilePath $BrowserPath -ArgumentList $edgeArgs | Out-Null

$ready = $false
for ($i = 0; $i -lt 40; $i++) {
    try {
        $test = Invoke-RestMethod -Uri "http://127.0.0.1:$Port/json/list" -TimeoutSec 2
        if ($test) { $ready = $true; break }
    } catch {}
    Start-Sleep -Milliseconds 500
}

if (-not $ready) {
    Write-Result @{ ok = $false; site = $Site; error = "Browser login gagal merespons (port CDP tidak terbuka)." }
    exit 1
}

$ws = $null
$activeWsUrl = ""
$cmdId = 1
$navigatedToOptions = $false
$deadline = (Get-Date).AddSeconds(240)

try {
    while ((Get-Date) -lt $deadline) {
        try {
            $targets = Invoke-RestMethod -Uri "http://127.0.0.1:$Port/json/list" -TimeoutSec 2
        } catch {
            Write-Result @{ ok = $false; site = $Site; error = "Jendela login ditutup sebelum selesai." }
            exit 0
        }

        $target = $targets | Where-Object {
            $_.type -eq 'page' -and $_.webSocketDebuggerUrl -and ($_.url -notmatch '^(devtools|chrome|edge)://')
        } | Select-Object -First 1

        if (-not $target) {
            Start-Sleep -Milliseconds 700
            continue
        }

        if ($target.webSocketDebuggerUrl -ne $activeWsUrl -or -not $ws -or $ws.State -ne [System.Net.WebSockets.WebSocketState]::Open) {
            if ($ws) { try { $ws.Dispose() } catch {} }
            $ws = New-Object System.Net.WebSockets.ClientWebSocket
            $ct = [System.Threading.CancellationToken]::None
            $ws.ConnectAsync([Uri]$target.webSocketDebuggerUrl, $ct).Wait()
            $activeWsUrl = $target.webSocketDebuggerUrl
        }

        if ($Site -eq 'pixiv') {
            $cRes = Invoke-Cdp $ws ($cmdId++) "Network.getCookies" @{ urls = @("https://www.pixiv.net", "https://pixiv.net") }
            $cookies = @()
            if ($cRes -and $cRes.result -and $cRes.result.cookies) { $cookies = $cRes.result.cookies }

            $sess = $cookies | Where-Object { $_.name -eq 'PHPSESSID' } | Select-Object -First 1
            $ev = Invoke-Cdp $ws ($cmdId++) "Runtime.evaluate" @{
                expression = "JSON.stringify({ href: location.href, ua: navigator.userAgent })"
                returnByValue = $true
            }
            $info = $null
            if ($ev -and $ev.result -and $ev.result.result -and $ev.result.result.value) {
                $info = $ev.result.result.value | ConvertFrom-Json
            }
            $href = if ($info) { [string]$info.href } else { "" }
            $ua = if ($info) { [string]$info.ua } else { "" }

            $validSess = $false
            if ($sess -and $sess.value) {
                if ($sess.value -match '^\d+_.+' -or ($sess.value.Length -ge 20 -and $href -match '^https://www\.pixiv\.net/')) {
                    $validSess = $true
                }
            }

            if ($validSess) {
                $pairs = @("PHPSESSID=$($sess.value)")
                $cf = $cookies | Where-Object { $_.name -eq 'cf_clearance' -and $_.value } | Select-Object -First 1
                if ($cf) { $pairs += "cf_clearance=$($cf.value)" }
                Write-Result @{
                    ok = $true
                    site = "pixiv"
                    cookie_header = ($pairs -join "; ")
                    user_agent = $ua
                }
                try { Invoke-Cdp $ws ($cmdId++) "Browser.close" @{} | Out-Null } catch {}
                exit 0
            }
        }
        elseif ($Site -eq 'rule34') {
            $cRes = Invoke-Cdp $ws ($cmdId++) "Network.getCookies" @{ urls = @("https://rule34.xxx", "https://api.rule34.xxx") }
            $cookies = @()
            if ($cRes -and $cRes.result -and $cRes.result.cookies) { $cookies = $cRes.result.cookies }

            $ev = Invoke-Cdp $ws ($cmdId++) "Runtime.evaluate" @{
                expression = "(function(){ var p=[location.href]; if(document.body){p.push(document.body.innerText||'');} var es=document.querySelectorAll('textarea,input'); for(var i=0;i<es.length;i++){if(es[i].value){p.push(es[i].value);}} return JSON.stringify({href:location.href,ua:navigator.userAgent,text:p.join('\n')}); })()"
                returnByValue = $true
            }
            $info = $null
            if ($ev -and $ev.result -and $ev.result.result -and $ev.result.result.value) {
                $info = $ev.result.result.value | ConvertFrom-Json
            }
            $href = if ($info) { [string]$info.href } else { "" }
            $ua = if ($info) { [string]$info.ua } else { "" }
            $text = if ($info) { [string]$info.text } else { "" }

            $ak = [regex]::Match($text, 'api_key=([a-zA-Z0-9]{16,})')
            $uid = [regex]::Match($text, 'user_id=(\d+)')

            if ($ak.Success -and $uid.Success) {
                $pairs = @()
                foreach ($cname in @("cf_clearance", "user_id", "pass_hash")) {
                    $ck = $cookies | Where-Object { $_.name -eq $cname -and $_.value } | Select-Object -First 1
                    if ($ck) { $pairs += "$cname=$($ck.value)" }
                }
                Write-Result @{
                    ok = $true
                    site = "rule34"
                    rule34_user_id = $uid.Groups[1].Value
                    rule34_api_key = $ak.Groups[1].Value
                    cookie_header = ($pairs -join "; ")
                    user_agent = $ua
                }
                try { Invoke-Cdp $ws ($cmdId++) "Browser.close" @{} | Out-Null } catch {}
                exit 0
            }

            $hasUidCookie = [bool]($cookies | Where-Object { $_.name -eq 'user_id' -and $_.value })
            $hasHashCookie = [bool]($cookies | Where-Object { $_.name -eq 'pass_hash' -and $_.value })
            if (-not $navigatedToOptions -and $hasUidCookie -and $hasHashCookie -and $href -notmatch 's=options') {
                $navigatedToOptions = $true
                Invoke-Cdp $ws ($cmdId++) "Page.navigate" @{ url = "https://rule34.xxx/index.php?page=account&s=options" } | Out-Null
            }
        }

        Start-Sleep -Milliseconds 1200
    }

    Write-Result @{ ok = $false; site = $Site; error = "Waktu tunggu login habis (4 menit)." }
} finally {
    if ($ws) { try { $ws.Dispose() } catch {} }
}
"##;

fn find_browser() -> Option<PathBuf> {
    let candidates = [
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
    ];
    for p in candidates {
        let pb = PathBuf::from(p);
        if pb.exists() {
            return Some(pb);
        }
    }
    None
}

fn pick_free_port() -> Result<u16, String> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("Gagal alokasi port lokal: {}", e))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("Gagal baca port lokal: {}", e))?
        .port();
    drop(listener);
    Ok(port)
}

pub fn capture_login_blocking(site: &str) -> Result<AuthCaptureResult, String> {
    let start_url = match site {
        "rule34" => "https://rule34.xxx/index.php?page=account&s=options",
        "pixiv" => "https://accounts.pixiv.net/login?return_to=https%3A%2F%2Fwww.pixiv.net%2F",
        _ => return Err("Situs belum didukung untuk login otomatis.".to_string()),
    };

    let browser = find_browser()
        .ok_or_else(|| "Microsoft Edge / Chrome tidak ditemukan di PC.".to_string())?;
    let port = pick_free_port()?;

    let ddir = data_dir();
    let profile_dir = ddir.join("auth_browser");
    let _ = fs::create_dir_all(&profile_dir);
    let script_path = ddir.join("auth_capture.ps1");
    let out_path = ddir.join(format!("auth_result_{}.json", site));
    let _ = fs::remove_file(&out_path);

    fs::write(&script_path, AUTH_SCRIPT)
        .map_err(|e| format!("Gagal menulis helper login: {}", e))?;

    let mut cmd = Command::new("powershell");
    cmd.args([
        "-NoProfile",
        "-ExecutionPolicy",
        "Bypass",
        "-File",
        &script_path.to_string_lossy(),
        "-Site",
        site,
        "-StartUrl",
        start_url,
        "-ProfileDir",
        &profile_dir.to_string_lossy(),
        "-OutFile",
        &out_path.to_string_lossy(),
        "-BrowserPath",
        &browser.to_string_lossy(),
        "-Port",
        &port.to_string(),
    ]);

    #[cfg(windows)]
    cmd.creation_flags(0x08000000);

    let status = cmd
        .status()
        .map_err(|e| format!("Gagal menjalankan helper login: {}", e))?;

    let raw = fs::read_to_string(&out_path)
        .map_err(|_| format!("Tidak ada hasil login (exit code {:?}).", status.code()))?;
    let _ = fs::remove_file(&out_path);

    let clean = raw.trim_start_matches('\u{feff}').trim();
    let parsed: AuthCaptureResult = serde_json::from_str(clean)
        .map_err(|e| format!("Gagal membaca hasil login: {}", e))?;

    if !parsed.ok {
        let msg = if parsed.error.is_empty() {
            "Login otomatis belum selesai.".to_string()
        } else {
            parsed.error
        };
        return Err(msg);
    }

    Ok(parsed)
}
