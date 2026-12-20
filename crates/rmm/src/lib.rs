mod health;
mod live;
mod preventive;
pub mod proxmox;
pub use health::collect_health;
pub use live::collect_live;
pub use preventive::collect_preventive;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::process::Command;
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;
const MAX_OUTPUT_BYTES: usize = 32 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandExecResult {
    pub ok: bool,
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: u64,
}

fn truncate_output(mut s: String) -> String {
    if s.len() > MAX_OUTPUT_BYTES {
        // Cortar en un límite de carácter: `truncate` entra en pánico en medio de un UTF-8.
        let mut cut = MAX_OUTPUT_BYTES;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
        s.push_str("\n...[output truncated to 32KB]");
    }
    s
}

/// Redacts tokens, API keys, passwords, and JWT-like secrets before logging or sending to AI models (AI-03).
pub fn redact_sensitive_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for line in input.lines() {
        let lower = line.to_lowercase();
        let mut rewritten = line.to_string();

        for prefix in ["bearer ", "gho_", "ghp_", "sk-proj-", "sk-"] {
            // Solo al inicio de una palabra: "agentdesk-server" no es una clave "sk-".
            let low = rewritten.to_lowercase();
            let found = low.match_indices(prefix).map(|(i, _)| i).find(|&i| {
                i == 0 || !low[..i].chars().next_back().is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            });
            if let Some(pos) = found {
                let tail_start = pos + prefix.len();
                let mut end = tail_start;
                for ch in rewritten[tail_start..].chars() {
                    if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.') {
                        end += ch.len_utf8();
                    } else {
                        break;
                    }
                }
                if end > tail_start + 4 {
                    rewritten.replace_range(pos..end, "[REDACTED_TOKEN]");
                }
            }
        }

        if lower.contains("password=")
            || lower.contains("password:")
            || lower.contains("pwd=")
            || lower.contains("secret=")
            || lower.contains("api_key=")
            || lower.contains("token=")
        {
            if let Some(eq_idx) = rewritten.find(['=', ':']) {
                let head = &rewritten[..=eq_idx];
                rewritten = format!("{head} [REDACTED]");
            }
        }

        out.push_str(&rewritten);
        out.push('\n');
    }
    if !input.ends_with('\n') && out.ends_with('\n') {
        out.pop();
    }
    out
}

pub mod tasks;

fn exec_error(msg: String, t0: Instant) -> CommandExecResult {
    CommandExecResult { ok: false, exit_code: -1, stdout: String::new(), stderr: msg, duration_ms: t0.elapsed().as_millis() as u64 }
}

/// Lee una tubería en un hilo aparte (si no, un programa que escribe mucho se
/// queda bloqueado esperando que alguien la vacíe).
fn drain<R: std::io::Read + Send + 'static>(r: Option<R>) -> std::sync::mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = r {
            let mut chunk = [0u8; 8192];
            while let Ok(n) = r.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                // Guardar un poco más del límite; el resto se descarta pero se sigue leyendo.
                if buf.len() < MAX_OUTPUT_BYTES * 2 {
                    buf.extend_from_slice(&chunk[..n]);
                }
            }
        }
        let _ = tx.send(buf);
    });
    rx
}

fn run_child(mut cmd: Command, timeout_secs: u64, env: &[(String, String)], t0: Instant) -> CommandExecResult {
    for (k, v) in env {
        cmd.env(k, v);
    }
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd.stdin(std::process::Stdio::null());
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return exec_error(format!("spawn error: {e}"), t0),
    };
    let out_rx = drain(child.stdout.take());
    let err_rx = drain(child.stderr.take());
    let collect = |rx: &std::sync::mpsc::Receiver<Vec<u8>>, wait: Duration| {
        truncate_output(String::from_utf8_lossy(&rx.recv_timeout(wait).unwrap_or_default()).into_owned())
    };

    // Scripts largos (instalar o actualizar programas): hasta 1 h.
    let deadline = Instant::now() + Duration::from_secs(timeout_secs.clamp(1, 3600));
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                // Un nieto (p. ej. un instalador) puede dejar la tubería abierta: no esperar para siempre.
                let stdout = collect(&out_rx, Duration::from_secs(5));
                let stderr = collect(&err_rx, Duration::from_secs(2));
                return CommandExecResult {
                    ok: status.success(),
                    exit_code: status.code().unwrap_or(-1),
                    stdout,
                    stderr,
                    duration_ms: t0.elapsed().as_millis() as u64,
                };
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let stdout = collect(&out_rx, Duration::from_secs(2));
                    let mut stderr = collect(&err_rx, Duration::from_secs(1));
                    if !stderr.is_empty() {
                        stderr.push('\n');
                    }
                    stderr.push_str(&format!("command timed out after {timeout_secs}s"));
                    return CommandExecResult { ok: false, exit_code: -2, stdout, stderr, duration_ms: t0.elapsed().as_millis() as u64 };
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return exec_error(format!("try_wait error: {e}"), t0),
        }
    }
}

pub fn execute_shell_command(shell: &str, command: &str, timeout_secs: u64) -> CommandExecResult {
    let t0 = Instant::now();
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return exec_error("empty command".into(), t0);
    }

    #[cfg(windows)]
    let cmd = if shell.eq_ignore_ascii_case("cmd") {
        let mut c = Command::new("cmd.exe");
        c.args(["/C", trimmed]);
        c
    } else {
        let mut c = Command::new("powershell.exe");
        c.args(["-NoProfile", "-NonInteractive", "-Command", trimmed]);
        c
    };

    #[cfg(not(windows))]
    let cmd = {
        let bash = shell.eq_ignore_ascii_case("bash") && std::path::Path::new("/bin/bash").exists();
        let mut c = Command::new(if bash { "/bin/bash" } else { "sh" });
        c.args(["-c", trimmed]);
        c
    };

    run_child(cmd, timeout_secs, &[], t0)
}

/// Ejecuta un script largo desde un archivo temporal (sin el límite de la línea de
/// comandos de Windows), con variables de entorno extra. Lo borra al terminar.
pub fn execute_script_file(shell: &str, body: &str, timeout_secs: u64, env: &[(String, String)]) -> CommandExecResult {
    let t0 = Instant::now();
    if body.trim().is_empty() {
        return exec_error("empty script".into(), t0);
    }
    let ext = match shell.to_ascii_lowercase().as_str() {
        "cmd" => "cmd",
        "bash" => "sh",
        _ => "ps1",
    };
    let nonce: u64 = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
        as u64)
        ^ (std::process::id() as u64) << 32;
    let path = std::env::temp_dir().join(format!("agentdesk-task-{nonce:x}.{ext}"));
    let mut bytes: Vec<u8> = Vec::new();
    match ext {
        // PowerShell 5.1 lee los .ps1 sin BOM como ANSI: con BOM se respetan los acentos.
        "ps1" => {
            bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            // La salida también en UTF-8 (por defecto sale en la página de códigos OEM).
            bytes.extend_from_slice(
                b"try { [Console]::OutputEncoding = [System.Text.Encoding]::UTF8; $OutputEncoding = [System.Text.Encoding]::UTF8 } catch {}\r\n",
            );
            bytes.extend_from_slice(body.as_bytes());
        }
        "cmd" => {
            bytes.extend_from_slice(b"@chcp 65001 >nul\r\n");
            bytes.extend_from_slice(body.replace("\r\n", "\n").replace('\n', "\r\n").as_bytes());
        }
        _ => bytes.extend_from_slice(body.replace("\r\n", "\n").as_bytes()),
    }
    if let Err(e) = std::fs::write(&path, &bytes) {
        return exec_error(format!("no se pudo escribir el script temporal: {e}"), t0);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700));
    }
    let p = path.to_string_lossy().to_string();
    let cmd = match ext {
        "cmd" => {
            let mut c = Command::new("cmd.exe");
            c.args(["/C", &p]);
            c
        }
        "sh" => {
            let bash = std::path::Path::new("/bin/bash").exists();
            let mut c = Command::new(if bash { "/bin/bash" } else { "sh" });
            c.arg(&p);
            c
        }
        _ => {
            let mut c = Command::new("powershell.exe");
            c.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", &p]);
            c
        }
    };
    let res = run_child(cmd, timeout_secs, env, t0);
    let _ = std::fs::remove_file(&path);
    res
}

fn run_ps_json(script: &str) -> serde_json::Value {
    let res = execute_shell_command("powershell", script, 15);
    if !res.ok {
        return json!({
            "error": res.stderr,
            "exit_code": res.exit_code,
        });
    }
    serde_json::from_str::<serde_json::Value>(res.stdout.trim()).unwrap_or_else(|_| {
        json!({
            "raw": res.stdout.trim()
        })
    })
}

pub fn collect_inventory() -> serde_json::Value {
    #[cfg(windows)]
    {
        let ps = r#"
$os = Get-CimInstance Win32_OperatingSystem
$cpu = Get-CimInstance Win32_Processor | Select-Object -First 1
$disks = Get-CimInstance Win32_LogicalDisk -Filter "DriveType=3" | ForEach-Object {
  [ordered]@{
    drive = $_.DeviceID
    total_gb = [math]::Round($_.Size / 1GB, 2)
    free_gb = [math]::Round($_.FreeSpace / 1GB, 2)
  }
}
$ips = (Get-NetIPAddress -AddressFamily IPv4 -ErrorAction SilentlyContinue | Where-Object { $_.IPAddress -notlike '127.*' -and $_.IPAddress -notlike '169.254.*' } | Select-Object -ExpandProperty IPAddress)
[ordered]@{
  hostname = $env:COMPUTERNAME
  os_caption = $os.Caption
  os_version = $os.Version
  arch = $os.OSArchitecture
  cpu = $cpu.Name
  cores = $cpu.NumberOfCores
  logical_processors = $cpu.NumberOfLogicalProcessors
  total_ram_gb = [math]::Round($os.TotalVisibleMemorySize / 1MB, 2)
  uptime_hours = [math]::Round(((Get-Date) - $os.LastBootUpTime).TotalHours, 1)
  ipv4 = @($ips)
  disks = @($disks)
} | ConvertTo-Json -Depth 4 -Compress
"#;
        run_ps_json(ps)
    }
    #[cfg(target_os = "linux")]
    {
        let host = hostname::get()
            .ok()
            .and_then(|s| s.into_string().ok())
            .unwrap_or_else(|| "unknown".into());
        let meminfo = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
        let cpuinfo = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
        let cpu = cpuinfo
            .lines()
            .find(|l| l.starts_with("model name"))
            .and_then(|l| l.split(':').nth(1))
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let logical = cpuinfo.lines().filter(|l| l.starts_with("processor")).count();
        let uptime_h = std::fs::read_to_string("/proc/uptime")
            .ok()
            .and_then(|s| s.split_whitespace().next().and_then(|v| v.parse::<f64>().ok()))
            .map(|s| (s / 360.0).round() / 10.0)
            .unwrap_or(0.0);
        let sh = |c: &str| execute_shell_command("sh", c, 10).stdout.trim().to_string();
        let disks: Vec<serde_json::Value> = sh("df -BG -P -x tmpfs -x devtmpfs -x squashfs -x overlay 2>/dev/null | tail -n +2")
            .lines()
            .filter_map(|l| {
                let c: Vec<&str> = l.split_whitespace().collect();
                (c.len() >= 6).then(|| {
                    json!({
                        "mount": c[5],
                        "total_gb": c[1].trim_end_matches('G').parse::<f64>().unwrap_or(0.0),
                        "free_gb": c[3].trim_end_matches('G').parse::<f64>().unwrap_or(0.0),
                    })
                })
            })
            .collect();
        json!({
            "hostname": host,
            "os_caption": sh(". /etc/os-release 2>/dev/null && echo \"$PRETTY_NAME\""),
            "os_version": sh("uname -r"),
            "arch": std::env::consts::ARCH,
            "cpu": cpu,
            "logical_processors": logical,
            "total_ram_gb": (meminfo_kb(&meminfo, "MemTotal") / 1024.0 / 1024.0 * 100.0).round() / 100.0,
            "uptime_hours": uptime_h,
            "ipv4": sh("hostname -I 2>/dev/null").split_whitespace().collect::<Vec<_>>(),
            "disks": disks,
        })
    }
    #[cfg(target_os = "macos")]
    {
        use sysinfo::{Disks, System};
        let sh = |c: &str| execute_shell_command("sh", c, 10).stdout.trim().to_string();
        let host = hostname::get()
            .ok()
            .and_then(|s| s.into_string().ok())
            .unwrap_or_else(|| "macOS".into());
        let ver = sh("sw_vers -productVersion 2>/dev/null");
        let build = sh("sw_vers -buildVersion 2>/dev/null");
        let cpu = sh("sysctl -n machdep.cpu.brand_string 2>/dev/null");
        let logical = sh("sysctl -n hw.ncpu 2>/dev/null").parse::<usize>().unwrap_or(1);
        let total_ram_gb = sh("sysctl -n hw.memsize 2>/dev/null")
            .parse::<f64>()
            .map(|b| (b / 1073741824.0 * 100.0).round() / 100.0)
            .unwrap_or(0.0);
        let uptime_h = (System::uptime() as f64 / 360.0).round() / 10.0;
        let ipv4: Vec<String> = sh("ifconfig 2>/dev/null | awk '/inet / && $2 != \"127.0.0.1\" {print $2}'")
            .lines()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty() && !s.starts_with("169.254."))
            .collect();
        let mut seen = std::collections::HashSet::new();
        let mut disks = Vec::new();
        for d in Disks::new_with_refreshed_list().list() {
            let m = d.mount_point().to_string_lossy().to_string();
            if m.starts_with("/System/Volumes/") || m.starts_with("/private/") || d.total_space() < 1_000_000_000 || !seen.insert(m.clone()) {
                continue;
            }
            disks.push(json!({
                "mount": m,
                "total_gb": (d.total_space() as f64 / 1e9 * 100.0).round() / 100.0,
                "free_gb": (d.available_space() as f64 / 1e9 * 100.0).round() / 100.0,
            }));
        }
        json!({
            "hostname": host,
            "os_caption": if ver.is_empty() { "macOS".to_string() } else { format!("macOS {ver}") },
            "os_version": if build.is_empty() { sh("uname -r") } else { build },
            "arch": std::env::consts::ARCH,
            "cpu": cpu,
            "logical_processors": logical,
            "total_ram_gb": total_ram_gb,
            "uptime_hours": uptime_h,
            "ipv4": ipv4,
            "disks": disks,
        })
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        let host = hostname::get()
            .ok()
            .and_then(|s| s.into_string().ok())
            .unwrap_or_else(|| "unknown".into());
        json!({
            "hostname": host,
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH
        })
    }
}

#[cfg(target_os = "linux")]
fn meminfo_kb(meminfo: &str, key: &str) -> f64 {
    meminfo
        .lines()
        .find(|l| l.starts_with(key) && l[key.len()..].starts_with(':'))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(0.0)
}

pub fn collect_metrics() -> serde_json::Value {
    #[cfg(windows)]
    {
        let ps = r#"
$os = Get-CimInstance Win32_OperatingSystem
$cpuLoad = (Get-CimInstance Win32_Processor | Measure-Object -Property LoadPercentage -Average).Average
$totalMb = [math]::Round($os.TotalVisibleMemorySize / 1024, 1)
$freeMb = [math]::Round($os.FreePhysicalMemory / 1024, 1)
$usedMb = [math]::Round($totalMb - $freeMb, 1)
$disk = Get-CimInstance Win32_LogicalDisk -Filter "DeviceID='C:'"
$diskFreePct = if ($disk -and $disk.Size -gt 0) { [math]::Round(($disk.FreeSpace / $disk.Size) * 100, 1) } else { 0 }
$topProcs = Get-Process | Sort-Object WorkingSet64 -Descending | Select-Object -First 6 | ForEach-Object {
  [ordered]@{ name = $_.ProcessName; pid = $_.Id; ram_mb = [math]::Round($_.WorkingSet64 / 1MB, 1) }
}
[ordered]@{
  hostname = $env:COMPUTERNAME
  cpu_load_pct = $cpuLoad
  ram_total_mb = $totalMb
  ram_used_mb = $usedMb
  ram_free_mb = $freeMb
  c_drive_free_pct = $diskFreePct
  process_count = (Get-Process).Count
  top_processes = @($topProcs)
} | ConvertTo-Json -Depth 4 -Compress
"#;
        run_ps_json(ps)
    }
    #[cfg(target_os = "linux")]
    {
        let meminfo = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
        let total = meminfo_kb(&meminfo, "MemTotal") / 1024.0;
        let avail = meminfo_kb(&meminfo, "MemAvailable") / 1024.0;
        let cores = std::fs::read_to_string("/proc/cpuinfo")
            .map(|c| c.lines().filter(|l| l.starts_with("processor")).count().max(1))
            .unwrap_or(1) as f64;
        let load1 = std::fs::read_to_string("/proc/loadavg")
            .ok()
            .and_then(|s| s.split_whitespace().next().and_then(|v| v.parse::<f64>().ok()))
            .unwrap_or(0.0);
        let sh = |c: &str| execute_shell_command("sh", c, 10).stdout.trim().to_string();
        let root_free = sh("df -P / | tail -1 | awk '{print 100 - $5}'").trim_end_matches('%').parse::<f64>().unwrap_or(0.0);
        let top: Vec<serde_json::Value> = sh("ps -eo comm,pid,rss --sort=-rss --no-headers | head -6")
            .lines()
            .filter_map(|l| {
                let c: Vec<&str> = l.split_whitespace().collect();
                (c.len() >= 3).then(|| json!({ "name": c[0], "pid": c[1].parse::<u32>().unwrap_or(0), "ram_mb": (c[2].parse::<f64>().unwrap_or(0.0) / 102.4).round() / 10.0 }))
            })
            .collect();
        json!({
            "hostname": hostname::get().ok().and_then(|s| s.into_string().ok()).unwrap_or_default(),
            "cpu_load_pct": ((load1 / cores * 100.0).min(100.0) * 10.0).round() / 10.0,
            "load_avg_1m": load1,
            "ram_total_mb": total.round(),
            "ram_used_mb": (total - avail).round(),
            "ram_free_mb": avail.round(),
            "c_drive_free_pct": root_free,
            "process_count": std::fs::read_dir("/proc").map(|d| d.flatten().filter(|e| e.file_name().to_string_lossy().chars().all(|c| c.is_ascii_digit())).count()).unwrap_or(0),
            "top_processes": top,
        })
    }
    #[cfg(target_os = "macos")]
    {
        use sysinfo::{Disks, System};
        let mut sys = System::new();
        sys.refresh_cpu_usage();
        sys.refresh_memory();
        let total = sys.total_memory() as f64 / 1_048_576.0;
        let used = sys.used_memory() as f64 / 1_048_576.0;
        let free = (total - used).max(0.0);
        let root_free = Disks::new_with_refreshed_list()
            .list()
            .iter()
            .find(|d| d.mount_point() == std::path::Path::new("/"))
            .filter(|d| d.total_space() > 0)
            .map(|d| (d.available_space() as f64 * 1000.0 / d.total_space() as f64).round() / 10.0)
            .unwrap_or(0.0);
        let sh = |c: &str| execute_shell_command("sh", c, 10).stdout;
        let top: Vec<serde_json::Value> = sh("ps -eo comm,pid,rss -r 2>/dev/null | tail -n +2 | head -6")
            .lines()
            .filter_map(|l| {
                let c: Vec<&str> = l.split_whitespace().collect();
                if c.len() < 3 {
                    return None;
                }
                let rss_kb = c.last()?.parse::<f64>().ok()?;
                let pid = c[c.len() - 2].parse::<u32>().unwrap_or(0);
                let name = c[..c.len() - 2].join(" ");
                let short = name.rsplit('/').next().unwrap_or(&name).to_string();
                Some(json!({ "name": short, "pid": pid, "ram_mb": (rss_kb / 102.4).round() / 10.0 }))
            })
            .collect();
        let proc_count = sh("ps -e -o pid= 2>/dev/null | wc -l")
            .trim()
            .parse::<usize>()
            .unwrap_or(0);
        json!({
            "hostname": System::host_name().unwrap_or_default(),
            "cpu_load_pct": (sys.global_cpu_usage() as f64 * 10.0).round() / 10.0,
            "ram_total_mb": total.round(),
            "ram_used_mb": used.round(),
            "ram_free_mb": free.round(),
            "c_drive_free_pct": root_free,
            "process_count": proc_count,
            "top_processes": top,
        })
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        json!({ "os": std::env::consts::OS, "status": "ok" })
    }
}

pub fn collect_services() -> serde_json::Value {
    #[cfg(windows)]
    {
        let ps = r#"
$interesting = Get-Service | Where-Object { $_.Name -match 'AgentDesk|PostgreSQL|docker|WinRM|Spooler|wuauserv|BITS' } | Select-Object -First 15 Name, DisplayName, Status, StartType
$stoppedAuto = Get-CimInstance Win32_Service -Filter "StartMode='Auto' AND State!='Running'" | Select-Object -First 10 Name, DisplayName, State
[ordered]@{
  key_services = @($interesting | ForEach-Object { [ordered]@{ name = $_.Name; display = $_.DisplayName; status = "$($_.Status)"; start = "$($_.StartType)" } })
  stopped_auto_services = @($stoppedAuto | ForEach-Object { [ordered]@{ name = $_.Name; display = $_.DisplayName; state = $_.State } })
} | ConvertTo-Json -Depth 4 -Compress
"#;
        run_ps_json(ps)
    }
    #[cfg(target_os = "linux")]
    {
        let sh = |c: &str| execute_shell_command("sh", c, 10).stdout;
        let key: Vec<serde_json::Value> = sh("for u in ssh sshd docker nginx apache2 httpd postgresql mysql mariadb cron crond agentdesk-agent agentdesk-server; do s=$(systemctl is-active $u 2>/dev/null); [ \"$s\" = inactive ] && ! systemctl list-unit-files $u.service >/dev/null 2>&1 && continue; [ -n \"$s\" ] && echo \"$u $s\"; done")
            .lines()
            .filter_map(|l| l.split_once(' ').map(|(n, st)| json!({ "name": n, "display": n, "status": st })))
            .collect();
        let failed: Vec<serde_json::Value> = sh("systemctl --failed --no-legend --plain --no-pager 2>/dev/null")
            .lines()
            .filter_map(|l| l.split_whitespace().next().map(|n| json!({ "name": n, "display": n, "state": "failed" })))
            .collect();
        json!({ "key_services": key, "stopped_auto_services": failed })
    }
    #[cfg(target_os = "macos")]
    {
        let sh = |c: &str| execute_shell_command("sh", c, 10).stdout;
        let out = sh("launchctl list 2>/dev/null | tail -n +2");
        let mut key = Vec::new();
        let mut failed = Vec::new();
        for l in out.lines() {
            let c: Vec<&str> = l.split_whitespace().collect();
            if c.len() < 3 {
                continue;
            }
            let pid = c[0];
            let status_code = c[1].parse::<i32>().unwrap_or(0);
            let label = c[2];
            let lower = label.to_ascii_lowercase();
            let running = pid != "-";
            if lower.contains("agentdesk")
                || lower.contains("ssh")
                || lower.contains("docker")
                || lower.contains("postgres")
                || lower.contains("cups")
                || lower.contains("screensharing")
                || lower.contains("ollama")
            {
                key.push(json!({
                    "name": label,
                    "display": label,
                    "status": if running { "Running" } else { "Stopped" },
                }));
            }
            if !running && status_code != 0 && failed.len() < 10 {
                failed.push(json!({ "name": label, "display": label, "state": format!("exit {status_code}") }));
            }
        }
        json!({ "key_services": key, "stopped_auto_services": failed })
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        json!({ "key_services": [] })
    }
}

/// Como `run_ps_json` pero para listados largos (software, servicios): salida en UTF-8,
/// sin el recorte de 32 KB (dejaba JSON inválido) y leyendo la salida mientras corre.
#[cfg(windows)]
fn run_ps_json_large(script: &str, timeout_secs: u64) -> serde_json::Value {
    let full = format!("[Console]::OutputEncoding = [System.Text.Encoding]::UTF8\n{script}");
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", &full]);
    cmd.creation_flags(CREATE_NO_WINDOW);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(cmd.output());
    });
    match rx.recv_timeout(Duration::from_secs(timeout_secs)) {
        Ok(Ok(out)) if out.status.success() => {
            let text = String::from_utf8_lossy(&out.stdout);
            serde_json::from_str::<serde_json::Value>(text.trim())
                .unwrap_or_else(|_| json!({ "error": "salida inválida" }))
        }
        Ok(Ok(out)) => json!({ "error": String::from_utf8_lossy(&out.stderr).trim().to_string() }),
        Ok(Err(e)) => json!({ "error": e.to_string() }),
        Err(_) => json!({ "error": "tiempo de espera agotado" }),
    }
}

/// Software instalado (pestaña "Software" del cliente). Aparte de `collect_inventory` para
/// no inflar el contexto que se manda a la IA.
pub fn collect_software() -> serde_json::Value {
    #[cfg(windows)]
    {
        let ps = r#"
$paths = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*','HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*','HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*'
$apps = Get-ItemProperty $paths -ErrorAction SilentlyContinue | Where-Object { $_.DisplayName -and -not $_.SystemComponent -and -not $_.ParentKeyName } |
  Sort-Object DisplayName -Unique | Select-Object -First 400 | ForEach-Object {
  [ordered]@{ name = "$($_.DisplayName)".Trim(); version = "$($_.DisplayVersion)"; publisher = "$($_.Publisher)".Trim(); installed = "$($_.InstallDate)"; size_mb = if ($_.EstimatedSize) { [math]::Round($_.EstimatedSize / 1024, 1) } else { 0 } }
}
[ordered]@{ software = @($apps) } | ConvertTo-Json -Depth 4 -Compress
"#;
        run_ps_json_large(ps, 30)
    }
    #[cfg(target_os = "linux")]
    {
        let sh = |c: &str| execute_shell_command("sh", c, 15).stdout;
        let out = sh("if command -v dpkg-query >/dev/null 2>&1; then dpkg-query -W -f='${Package}\\t${Version}\\t${Maintainer}\\n' 2>/dev/null; elif command -v rpm >/dev/null 2>&1; then rpm -qa --qf '%{NAME}\\t%{VERSION}-%{RELEASE}\\t%{VENDOR}\\n' 2>/dev/null; fi | sort | head -400");
        let list: Vec<serde_json::Value> = out
            .lines()
            .filter_map(|l| {
                let mut it = l.split('\t');
                let name = it.next()?.trim();
                (!name.is_empty()).then(|| {
                    json!({
                        "name": name,
                        "version": it.next().unwrap_or("").trim(),
                        "publisher": it.next().unwrap_or("").trim(),
                    })
                })
            })
            .collect();
        json!({ "software": list })
    }
    #[cfg(target_os = "macos")]
    {
        let mut list = Vec::new();
        if let Ok(rd) = std::fs::read_dir("/Applications") {
            let mut apps: Vec<_> = rd.flatten().collect();
            apps.sort_by_key(|e| e.file_name());
            for e in apps {
                let p = e.path();
                if p.extension().and_then(|s| s.to_str()) != Some("app") {
                    continue;
                }
                let name = p
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let plist = p.join("Contents").join("Info.plist");
                let ver = if plist.exists() {
                    std::process::Command::new("defaults")
                        .args(["read", &plist.to_string_lossy(), "CFBundleShortVersionString"])
                        .output()
                        .ok()
                        .filter(|o| o.status.success())
                        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                list.push(json!({
                    "name": name,
                    "version": ver,
                    "publisher": "macOS App",
                }));
                if list.len() >= 300 {
                    break;
                }
            }
        }
        let brew = execute_shell_command("sh", "command -v brew >/dev/null 2>&1 && brew list --versions 2>/dev/null | head -100", 12).stdout;
        for l in brew.lines() {
            if list.len() >= 400 {
                break;
            }
            let mut it = l.split_whitespace();
            let Some(name) = it.next() else { continue };
            let ver = it.next().unwrap_or("");
            list.push(json!({ "name": name, "version": ver, "publisher": "Homebrew" }));
        }
        json!({ "software": list })
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        json!({ "software": [] })
    }
}

/// Todos los servicios con estado y tipo de inicio (pestaña "Servicios").
pub fn collect_services_full() -> serde_json::Value {
    #[cfg(windows)]
    {
        let ps = r#"
$svc = Get-CimInstance Win32_Service | Sort-Object DisplayName | ForEach-Object {
  [ordered]@{ name = $_.Name; display = $_.DisplayName; status = "$($_.State)"; start = "$($_.StartMode)" }
}
[ordered]@{ services = @($svc) } | ConvertTo-Json -Depth 4 -Compress
"#;
        run_ps_json_large(ps, 30)
    }
    #[cfg(target_os = "linux")]
    {
        let sh = |c: &str| execute_shell_command("sh", c, 15).stdout;
        let enabled: std::collections::HashMap<String, String> = sh("systemctl list-unit-files --type=service --no-legend --plain --no-pager 2>/dev/null")
            .lines()
            .filter_map(|l| {
                let mut it = l.split_whitespace();
                Some((it.next()?.trim_end_matches(".service").to_string(), it.next().unwrap_or("").to_string()))
            })
            .collect();
        let list: Vec<serde_json::Value> = sh("systemctl list-units --type=service --all --no-legend --plain --no-pager 2>/dev/null")
            .lines()
            .filter_map(|l| {
                let c: Vec<&str> = l.split_whitespace().collect();
                if c.len() < 4 {
                    return None;
                }
                let name = c[0].trim_end_matches(".service");
                let state = match c[3] {
                    "running" => "Running",
                    "failed" => "Failed",
                    _ => "Stopped",
                };
                let desc = if c.len() > 4 { c[4..].join(" ") } else { name.to_string() };
                let start = match enabled.get(name).map(String::as_str) {
                    Some("enabled") => "Auto",
                    Some("disabled") => "Disabled",
                    _ => "Manual",
                };
                Some(json!({ "name": name, "display": desc, "status": state, "start": start }))
            })
            .collect();
        json!({ "services": list })
    }
    #[cfg(target_os = "macos")]
    {
        let out = execute_shell_command("sh", "launchctl list 2>/dev/null | tail -n +2 | head -300", 10).stdout;
        let list: Vec<serde_json::Value> = out
            .lines()
            .filter_map(|l| {
                let c: Vec<&str> = l.split_whitespace().collect();
                if c.len() < 3 {
                    return None;
                }
                let running = c[0] != "-";
                let code = c[1].parse::<i32>().unwrap_or(0);
                let name = c[2];
                let status = if running {
                    "Running"
                } else if code != 0 {
                    "Failed"
                } else {
                    "Stopped"
                };
                Some(json!({ "name": name, "display": name, "status": status, "start": "Auto" }))
            })
            .collect();
        json!({ "services": list })
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        json!({ "services": [] })
    }
}

pub fn collect_recent_events() -> serde_json::Value {
    #[cfg(windows)]
    {
        let ps = r#"
$events = Get-WinEvent -FilterHashtable @{ LogName = 'System','Application'; Level = 1,2,3 } -MaxEvents 12 -ErrorAction SilentlyContinue | ForEach-Object {
  [ordered]@{
    time = $_.TimeCreated.ToString('o')
    log = $_.LogName
    level = $_.LevelDisplayName
    provider = $_.ProviderName
    id = $_.Id
    message = (($_.Message -replace '\s+', ' ').Substring(0, [math]::Min(180, ($_.Message -replace '\s+', ' ').Length)))
  }
}
[ordered]@{
  recent_warnings_errors = @($events)
} | ConvertTo-Json -Depth 4 -Compress
"#;
        let raw = run_ps_json(ps);
        let redacted_str = redact_sensitive_text(&raw.to_string());
        serde_json::from_str(&redacted_str).unwrap_or(raw)
    }
    #[cfg(not(windows))]
    {
        json!({ "recent_warnings_errors": [] })
    }
}

/// Logs para el análisis con IA: errores y advertencias recientes del sistema,
/// servicios caídos y eventos críticos (cortes, pantallazos, disco). Ya viene
/// redactado. En Windows usa el Visor de eventos; en Linux journalctl/systemd;
/// en macOS `log show`.
pub fn collect_logs() -> serde_json::Value {
    #[cfg(windows)]
    let raw = {
        let ps = r#"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$since = (Get-Date).AddHours(-48)
function Short($m) { $t = ($m -replace '\s+', ' ').Trim(); if ($t.Length -gt 300) { $t.Substring(0,300) } else { $t } }
$ev = Get-WinEvent -FilterHashtable @{ LogName = 'System','Application'; Level = 1,2,3; StartTime = $since } -MaxEvents 400 -ErrorAction SilentlyContinue
$groups = $ev | Group-Object { "$($_.LogName)|$($_.ProviderName)|$($_.Id)" } | Sort-Object Count -Descending | Select-Object -First 40 | ForEach-Object {
  $f = $_.Group | Select-Object -First 1
  [ordered]@{ log = $f.LogName; level = $f.LevelDisplayName; provider = $f.ProviderName; id = $f.Id; count = $_.Count;
              last = $f.TimeCreated.ToString('s'); message = (Short $f.Message) }
}
$critIds = @{ 'Microsoft-Windows-Kernel-Power' = @(41); 'BugCheck' = @(1001); 'disk' = @(7, 51, 153); 'Ntfs' = @(55, 98); 'Microsoft-Windows-WHEA-Logger' = @(1, 17, 18, 19); 'EventLog' = @(6008) }
$crit = $ev | Where-Object { $critIds.ContainsKey($_.ProviderName) -and $critIds[$_.ProviderName] -contains $_.Id } | Select-Object -First 15 | ForEach-Object {
  [ordered]@{ time = $_.TimeCreated.ToString('s'); provider = $_.ProviderName; id = $_.Id; message = (Short $_.Message) }
}
$crashes = $ev | Where-Object { $_.ProviderName -in @('Application Error','Application Hang','Windows Error Reporting') } | Select-Object -First 12 | ForEach-Object {
  [ordered]@{ time = $_.TimeCreated.ToString('s'); provider = $_.ProviderName; id = $_.Id; message = (Short $_.Message) }
}
$stopped = Get-CimInstance Win32_Service -Filter "StartMode='Auto' AND State!='Running'" -ErrorAction SilentlyContinue | Select-Object -First 15 | ForEach-Object { [ordered]@{ name = $_.Name; display = $_.DisplayName; state = $_.State; exit_code = $_.ExitCode } }
$os = Get-CimInstance Win32_OperatingSystem
$disks = Get-CimInstance Win32_LogicalDisk -Filter "DriveType=3" | ForEach-Object { [ordered]@{ drive = $_.DeviceID; free_pct = if ($_.Size) { [math]::Round($_.FreeSpace / $_.Size * 100, 1) } else { 0 } } }
[ordered]@{
  os = "$($os.Caption) $($os.Version)"
  uptime_hours = [math]::Round(((Get-Date) - $os.LastBootUpTime).TotalHours, 1)
  window_hours = 48
  total_errors_warnings = @($ev).Count
  top_event_groups = @($groups)
  critical_events = @($crit)
  app_crashes = @($crashes)
  stopped_auto_services = @($stopped)
  disks = @($disks)
} | ConvertTo-Json -Depth 5 -Compress
"#;
        let res = execute_shell_command("powershell", ps, 45);
        if res.ok {
            serde_json::from_str::<serde_json::Value>(res.stdout.trim())
                .unwrap_or_else(|_| json!({ "raw": res.stdout.trim() }))
        } else {
            json!({ "error": res.stderr, "exit_code": res.exit_code })
        }
    };
    #[cfg(target_os = "linux")]
    let raw = {
        let run = |cmd: &str| {
            let r = execute_shell_command("sh", cmd, 20);
            if r.stdout.trim().is_empty() { r.stderr } else { r.stdout }
        };
        json!({
            "os": run(". /etc/os-release 2>/dev/null && echo \"$PRETTY_NAME\" || uname -sr").trim(),
            "kernel": run("uname -r").trim(),
            "uptime": run("uptime").trim(),
            "window_hours": 48,
            "journal_errors_warnings": run("journalctl -p warning --since '48 hours ago' -n 200 --no-pager -o short-iso 2>&1 | tail -n 200"),
            "failed_units": run("systemctl --failed --no-legend --no-pager 2>&1"),
            "kernel_errors": run("(dmesg --level=emerg,alert,crit,err,warn -T 2>/dev/null || journalctl -k -p warning -n 60 --no-pager 2>&1) | tail -n 60"),
            "disk_usage": run("df -hP -x tmpfs -x devtmpfs -x squashfs -x overlay 2>&1"),
            "memory": run("free -m 2>&1"),
            "oom_kills": run("journalctl -k --since '7 days ago' --no-pager 2>/dev/null | grep -i 'out of memory' | tail -n 10"),
            "auth_failures": run("journalctl --since '48 hours ago' --no-pager 2>/dev/null | grep -iE 'failed password|authentication failure|invalid user' | tail -n 20"),
        })
    };
    #[cfg(target_os = "macos")]
    let raw = {
        let run = |cmd: &str| execute_shell_command("sh", cmd, 30).stdout;
        json!({
            "os": run("sw_vers 2>&1").trim(),
            "uptime": run("uptime").trim(),
            "window_hours": 2,
            "errors": run("log show --last 2h --style compact --predicate 'messageType == error OR messageType == fault' 2>/dev/null | tail -n 200"),
            "disk_usage": run("df -h 2>&1"),
        })
    };
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    let raw = json!({ "os": std::env::consts::OS, "error": "logs no soportados en este sistema" });

    redact_json(raw)
}

/// Redacta cada texto de un JSON por separado (redactar el JSON serializado
/// entero puede romperlo y terminar enviando el original).
pub fn redact_json(v: serde_json::Value) -> serde_json::Value {
    match v {
        serde_json::Value::String(s) => serde_json::Value::String(redact_sensitive_text(&s)),
        serde_json::Value::Array(a) => serde_json::Value::Array(a.into_iter().map(redact_json).collect()),
        serde_json::Value::Object(o) => {
            serde_json::Value::Object(o.into_iter().map(|(k, v)| (k, redact_json(v))).collect())
        }
        other => other,
    }
}

pub fn collect_hardware_resources() -> serde_json::Value {
    #[cfg(windows)]
    {
        let ps = r#"
$cpu = Get-CimInstance Win32_Processor | Select-Object -First 1 Name, NumberOfCores, NumberOfLogicalProcessors, LoadPercentage, MaxClockSpeed
$os = Get-CimInstance Win32_OperatingSystem | Select-Object CSName, Caption, TotalVisibleMemorySize, FreePhysicalMemory, LastBootUpTime
$totalRamGb = if ($os.TotalVisibleMemorySize) { [math]::Round($os.TotalVisibleMemorySize / 1MB, 2) } else { 0 }
$freeRamGb = if ($os.FreePhysicalMemory) { [math]::Round($os.FreePhysicalMemory / 1MB, 2) } else { 0 }
$usedRamGb = [math]::Round([math]::Max(0, $totalRamGb - $freeRamGb), 2)
$ramPct = if ($totalRamGb -gt 0) { [math]::Round(($usedRamGb / $totalRamGb) * 100.0, 1) } else { 0 }
$uptimeHours = if ($os.LastBootUpTime) { [math]::Round(((Get-Date) - $os.LastBootUpTime).TotalHours, 1) } else { 0 }

$disks = Get-CimInstance Win32_LogicalDisk -Filter "DriveType=3" | ForEach-Object {
  $tot = if ($_.Size) { [math]::Round($_.Size / 1GB, 1) } else { 0 }
  $free = if ($_.FreeSpace) { [math]::Round($_.FreeSpace / 1GB, 1) } else { 0 }
  $usedPct = if ($tot -gt 0) { [math]::Round((($tot - $free) / $tot) * 100.0, 1) } else { 0 }
  $st = if ($usedPct -ge 92) { 'critical' } elseif ($usedPct -ge 80) { 'warn' } else { 'healthy' }
  [ordered]@{
    drive = $_.DeviceID
    label = if ($_.VolumeName) { $_.VolumeName } else { 'Local Disk' }
    total_gb = $tot
    free_gb = $free
    used_pct = $usedPct
    status = $st
  }
}

$gpuLoad = $null
try {
  if (Get-Command nvidia-smi -ErrorAction SilentlyContinue) {
    $nv = (nvidia-smi --query-gpu=utilization.gpu --format=csv,noheader,nounits | Select-Object -First 1)
    if ($nv -match '^\s*(\d+)') { $gpuLoad = [double]$Matches[1] }
  }
  if ($null -eq $gpuLoad) {
    $sum = (Get-Counter '\GPU Engine(*engtype_3D)\Utilization Percentage' -ErrorAction Stop).CounterSamples | Measure-Object CookedValue -Sum | Select-Object -ExpandProperty Sum
    if ($null -ne $sum) { $gpuLoad = [math]::Round([math]::Min(100, [double]$sum), 1) }
  }
} catch {}

$gpus = Get-CimInstance Win32_VideoController | ForEach-Object {
  $vramGb = if ($_.AdapterRAM -and $_.AdapterRAM -gt 0) { [math]::Round($_.AdapterRAM / 1GB, 2) } else { $null }
  [ordered]@{
    name = $_.Name
    vram_gb = $vramGb
    driver = $_.DriverVersion
    status = $_.Status
    load_pct = $gpuLoad
  }
}

$users = Get-CimInstance Win32_UserAccount -Filter "LocalAccount=True" -ErrorAction SilentlyContinue | Select-Object -First 25 | ForEach-Object {
  [ordered]@{
    name = $_.Name
    full_name = if ($_.FullName) { $_.FullName } else { '' }
    enabled = (-not $_.Disabled)
  }
}

$sessions = @()
try {
  $qLines = quser 2>$null
  if ($qLines) {
    foreach ($line in ($qLines | Select-Object -Skip 1)) {
      $clean = ($line -replace '^>', ' ').Trim()
      if ($clean -match '^(\S+)\s+(?:(\S+)\s+)?(\d+)\s+(\S+)') {
        $sessions += [ordered]@{
          username = $Matches[1]
          session_name = if ($Matches[2]) { $Matches[2] } else { '' }
          id = $Matches[3]
          state = $Matches[4]
        }
      }
    }
  }
} catch {}

$rdpLimitMin = $null
try {
  $ms = (Get-ItemProperty -Path 'HKLM:\SOFTWARE\Policies\Microsoft\Windows NT\Terminal Services' -Name MaxDisconnectionTime -ErrorAction Stop).MaxDisconnectionTime
  if ($ms -gt 0) { $rdpLimitMin = [int]($ms / 60000) }
} catch {}

[ordered]@{
  hostname = $os.CSName
  os_caption = $os.Caption
  uptime_hours = $uptimeHours
  collected_at = (Get-Date).ToUniversalTime().ToString('o')
  cpu = [ordered]@{
    name = $cpu.Name
    cores = $cpu.NumberOfCores
    logical_processors = $cpu.NumberOfLogicalProcessors
    load_pct = if ($null -ne $cpu.LoadPercentage) { [double]$cpu.LoadPercentage } else { 0.0 }
    max_clock_mhz = $cpu.MaxClockSpeed
  }
  ram = [ordered]@{
    total_gb = $totalRamGb
    used_gb = $usedRamGb
    free_gb = $freeRamGb
    load_pct = $ramPct
  }
  disks = @($disks)
  gpus = @($gpus)
  windows_users = @($users)
  windows_sessions = @($sessions)
  rdp_disconnect_limit_min = $rdpLimitMin
} | ConvertTo-Json -Depth 6 -Compress
"#;
        run_ps_json(ps)
    }
    #[cfg(target_os = "macos")]
    {
        use sysinfo::{Disks, System};
        let mut sys = System::new();
        sys.refresh_cpu_usage();
        sys.refresh_memory();
        let sh = |c: &str| execute_shell_command("sh", c, 10).stdout.trim().to_string();
        let cpu_name = sh("sysctl -n machdep.cpu.brand_string 2>/dev/null");
        let logical = sh("sysctl -n hw.ncpu 2>/dev/null")
            .parse::<u64>()
            .unwrap_or(sys.cpus().len() as u64);
        let physical = sh("sysctl -n hw.physicalcpu 2>/dev/null")
            .parse::<u64>()
            .unwrap_or(logical);
        let load = (sys.global_cpu_usage() as f64 * 10.0).round() / 10.0;

        let total_gb = (sys.total_memory() as f64 / 1073741824.0 * 100.0).round() / 100.0;
        let used_gb = (sys.used_memory() as f64 / 1073741824.0 * 100.0).round() / 100.0;
        let free_gb = (total_gb - used_gb).max(0.0);
        let ram_pct = if total_gb > 0.0 {
            ((used_gb / total_gb) * 1000.0).round() / 10.0
        } else {
            0.0
        };

        let mut seen = std::collections::HashSet::new();
        let mut disks = Vec::new();
        for d in Disks::new_with_refreshed_list().list() {
            let m = d.mount_point().to_string_lossy().to_string();
            let tot = d.total_space();
            if m.starts_with("/System/Volumes/")
                || m.starts_with("/private/")
                || tot < 1_000_000_000
                || !seen.insert(m.clone())
            {
                continue;
            }
            let av = d.available_space();
            let tg = (tot as f64 / 1e9 * 10.0).round() / 10.0;
            let fg = (av as f64 / 1e9 * 10.0).round() / 10.0;
            let up = ((tot - av) as f64 * 1000.0 / tot as f64).round() / 10.0;
            disks.push(json!({ "mount": m, "total_gb": tg, "free_gb": fg, "used_pct": up }));
        }

        let gpu_raw = sh("system_profiler SPDisplaysDataType 2>/dev/null");
        let mut gpus = Vec::new();
        for line in gpu_raw.lines() {
            if let Some(name) = line.trim().strip_prefix("Chipset Model:") {
                gpus.push(json!({ "name": name.trim(), "load_pct": null }));
            }
        }
        let users: Vec<String> = sh("who | awk '{print $1}' | sort -u")
            .lines()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        json!({
            "hostname": System::host_name().unwrap_or_default(),
            "cpu": { "name": cpu_name, "cores": physical, "logical_processors": logical, "load_pct": load },
            "ram": { "total_gb": total_gb, "used_gb": used_gb, "free_gb": free_gb, "load_pct": ram_pct },
            "disks": disks,
            "gpus": gpus,
            "windows_users": users,
            "windows_sessions": []
        })
    }
    #[cfg(target_os = "linux")]
    {
        use sysinfo::{Disks, System};
        let mut sys = System::new_all();
        std::thread::sleep(std::time::Duration::from_millis(120));
        sys.refresh_cpu_all();
        sys.refresh_memory();

        let host = hostname::get()
            .ok()
            .and_then(|s| s.into_string().ok())
            .unwrap_or_else(|| "linux".into());
        let os_caption = std::fs::read_to_string("/etc/os-release")
            .ok()
            .and_then(|raw| {
                raw.lines()
                    .find_map(|l| l.strip_prefix("PRETTY_NAME="))
                    .map(|v| v.trim().trim_matches('"').to_string())
            })
            .unwrap_or_else(|| "Linux".into());
        let uptime_hours = std::fs::read_to_string("/proc/uptime")
            .ok()
            .and_then(|s| s.split_whitespace().next().and_then(|v| v.parse::<f64>().ok()))
            .map(|sec| ((sec / 3600.0) * 10.0).round() / 10.0)
            .unwrap_or(0.0);

        let cpuinfo = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
        let cpu_name = cpuinfo
            .lines()
            .find_map(|l| l.strip_prefix("model name"))
            .and_then(|l| l.split_once(':'))
            .map(|(_, v)| v.trim().to_string())
            .unwrap_or_else(|| "CPU Linux".into());
        let logical = sys.cpus().len();
        let cores = sys.physical_core_count().unwrap_or(logical);
        let cpu_pct = ((sys.global_cpu_usage() as f64) * 10.0).round() / 10.0;
        let max_clock_mhz = sys.cpus().first().map(|c| c.frequency()).unwrap_or(0);

        let total_gb = ((sys.total_memory() as f64 / (1024.0 * 1024.0 * 1024.0)) * 100.0).round() / 100.0;
        let used_gb = ((sys.used_memory() as f64 / (1024.0 * 1024.0 * 1024.0)) * 100.0).round() / 100.0;
        let free_gb = (total_gb - used_gb).max(0.0);
        let ram_pct = if total_gb > 0.0 {
            ((used_gb / total_gb) * 1000.0).round() / 10.0
        } else {
            0.0
        };

        let disks_list = Disks::new_with_refreshed_list();
        let mut seen_mounts = std::collections::HashSet::new();
        let mut disks = Vec::new();
        for d in disks_list.list() {
            let mount = d.mount_point().to_string_lossy().into_owned();
            if mount.starts_with("/boot") || mount.starts_with("/snap") || mount.starts_with("/var/") {
                continue;
            }
            if !seen_mounts.insert(mount.clone()) {
                continue;
            }
            let tot = ((d.total_space() as f64 / 1_000_000_000.0) * 10.0).round() / 10.0;
            let free = ((d.available_space() as f64 / 1_000_000_000.0) * 10.0).round() / 10.0;
            if tot <= 0.0 {
                continue;
            }
            let used_pct = (((tot - free) / tot) * 1000.0).round() / 10.0;
            let status = if used_pct >= 92.0 {
                "critical"
            } else if used_pct >= 80.0 {
                "warn"
            } else {
                "healthy"
            };
            disks.push(json!({
                "drive": mount,
                "label": d.file_system().to_string_lossy(),
                "total_gb": tot,
                "free_gb": free,
                "used_pct": used_pct,
                "status": status,
            }));
        }

        let gpu_load: Option<f64> = Command::new("nvidia-smi")
            .args(["--query-gpu=utilization.gpu", "--format=csv,noheader,nounits"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .next()
                    .and_then(|l| l.trim().parse::<f64>().ok())
            })
            .or_else(|| {
                (0..4).find_map(|i| {
                    std::fs::read_to_string(format!("/sys/class/drm/card{i}/device/gpu_busy_percent"))
                        .ok()
                        .and_then(|s| s.trim().parse::<f64>().ok())
                })
            });

        let mut gpus = Vec::new();
        if let Ok(out) = Command::new("lspci").output() {
            if out.status.success() {
                for line in String::from_utf8_lossy(&out.stdout).lines() {
                    if line.contains("VGA compatible controller")
                        || line.contains("3D controller")
                        || line.contains("Display controller")
                    {
                        let name = line
                            .split_once(':')
                            .and_then(|(_, r)| r.split_once(':'))
                            .map(|(_, n)| n.trim().to_string())
                            .unwrap_or_else(|| line.trim().to_string());
                        gpus.push(json!({
                            "name": name,
                            "vram_gb": serde_json::Value::Null,
                            "driver": "",
                            "status": "OK",
                            "load_pct": gpu_load,
                        }));
                    }
                }
            }
        }

        let mut users = Vec::new();
        if let Ok(passwd) = std::fs::read_to_string("/etc/passwd") {
            for line in passwd.lines() {
                let cols: Vec<&str> = line.split(':').collect();
                if cols.len() >= 7 {
                    if let Ok(uid) = cols[2].parse::<u32>() {
                        let shell = cols[6];
                        if uid >= 1000
                            && uid < 65534
                            && !shell.ends_with("nologin")
                            && !shell.ends_with("false")
                        {
                            users.push(json!({
                                "name": cols[0],
                                "full_name": cols[4].split(',').next().unwrap_or(""),
                                "enabled": true,
                            }));
                        }
                    }
                }
            }
        }

        let mut sessions = Vec::new();
        if let Ok(out) = Command::new("loginctl").args(["list-sessions", "--no-legend"]).output() {
            if out.status.success() {
                for line in String::from_utf8_lossy(&out.stdout).lines() {
                    let cols: Vec<&str> = line.split_whitespace().collect();
                    if cols.len() >= 3 {
                        sessions.push(json!({
                            "id": cols[0],
                            "username": cols[2],
                            "session_name": cols.get(3).copied().unwrap_or(""),
                            "state": "Active",
                        }));
                    }
                }
            }
        }

        json!({
            "hostname": host,
            "os_caption": os_caption,
            "uptime_hours": uptime_hours,
            "cpu": {
                "name": cpu_name,
                "cores": cores,
                "logical_processors": logical,
                "load_pct": cpu_pct,
                "max_clock_mhz": max_clock_mhz,
            },
            "ram": {
                "total_gb": total_gb,
                "used_gb": used_gb,
                "free_gb": free_gb,
                "load_pct": ram_pct,
            },
            "disks": disks,
            "gpus": gpus,
            "windows_users": users,
            "windows_sessions": sessions,
        })
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        json!({
            "hostname": "unknown",
            "cpu": { "name": "unknown", "cores": 0, "logical_processors": 0, "load_pct": 0.0 },
            "ram": { "total_gb": 0.0, "used_gb": 0.0, "free_gb": 0.0, "load_pct": 0.0 },
            "disks": [],
            "gpus": [],
            "windows_users": [],
            "windows_sessions": []
        })
    }
}

pub fn trigger_reboot(delay_secs: u64) -> CommandExecResult {
    let delay = delay_secs.clamp(2, 120);
    #[cfg(windows)]
    {
        execute_shell_command(
            "powershell",
            &format!(
                "shutdown.exe /r /t {delay} /c 'AgentDesk: reinicio remoto con auto-reconexion'"
            ),
            10,
        )
    }
    #[cfg(target_os = "macos")]
    {
        let script = format!(
            "sleep {delay}; (osascript -e 'tell application \"System Events\" to restart' >/dev/null 2>&1 || shutdown -r now) &"
        );
        execute_shell_command("sh", &script, 10)
    }
    #[cfg(target_os = "linux")]
    {
        let script = format!(
            "nohup sh -c 'sleep {delay} && (systemctl reboot || reboot)' >/dev/null 2>&1 &"
        );
        execute_shell_command("bash", &script, 5)
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        let _ = delay;
        CommandExecResult {
            ok: false,
            exit_code: -1,
            stdout: String::new(),
            stderr: "reboot solo soportado en Windows, macOS y Linux".into(),
            duration_ms: 0,
        }
    }
}

pub fn lock_workstation() -> CommandExecResult {
    #[cfg(windows)]
    {
        execute_shell_command("powershell", "rundll32.exe user32.dll,LockWorkStation", 10)
    }
    #[cfg(target_os = "macos")]
    {
        execute_shell_command("sh", "pmset displaysleepnow", 10)
    }
    #[cfg(target_os = "linux")]
    {
        execute_shell_command(
            "bash",
            "loginctl lock-sessions || xdg-screensaver lock",
            10,
        )
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        CommandExecResult {
            ok: false,
            exit_code: -1,
            stdout: String::new(),
            stderr: "lock solo soportado en Windows, macOS y Linux".into(),
            duration_ms: 0,
        }
    }
}

pub fn sign_out_windows_user(session_id: Option<&str>) -> CommandExecResult {
    #[cfg(windows)]
    {
        let cmd = match session_id.map(str::trim).filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())) {
            Some(id) => format!("logoff {id}"),
            None => "shutdown.exe /l".to_string(),
        };
        execute_shell_command("powershell", &cmd, 10)
    }
    #[cfg(target_os = "macos")]
    {
        let _ = session_id;
        execute_shell_command(
            "sh",
            "osascript -e 'tell application \"System Events\" to log out'",
            10,
        )
    }
    #[cfg(target_os = "linux")]
    {
        let cmd = match session_id
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
        {
            Some(id) => format!("loginctl terminate-session {id}"),
            None => "loginctl terminate-user \"$USER\"".to_string(),
        };
        execute_shell_command("bash", &cmd, 10)
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        let _ = session_id;
        CommandExecResult {
            ok: false,
            exit_code: -1,
            stdout: String::new(),
            stderr: "signout solo soportado en Windows, macOS y Linux".into(),
            duration_ms: 0,
        }
    }
}

/// Script de PowerShell que fija (o quita, con 0) el límite de Windows para sesiones de
/// Escritorio remoto desconectadas: pasado ese tiempo Windows cierra la sesión sola. Con
/// límite también deja una sola sesión por usuario, así al volver a entrar se reconecta a la
/// misma en vez de abrir otra. Es la misma directiva de equipo que se ve en gpedit
/// (Servicios de Escritorio remoto › Límites de tiempo de sesión).
pub fn rdp_disconnect_limit_script(minutes: u32) -> String {
    let minutes = minutes.min(7 * 24 * 60);
    let set = if minutes == 0 {
        "Remove-ItemProperty -Path $k -Name MaxDisconnectionTime -ErrorAction SilentlyContinue".to_string()
    } else {
        format!(
            "New-ItemProperty -Path $k -Name MaxDisconnectionTime -PropertyType DWord -Value {} -Force | Out-Null; \
New-ItemProperty -Path $k -Name fSingleSessionPerUser -PropertyType DWord -Value 1 -Force | Out-Null",
            u64::from(minutes) * 60_000
        )
    };
    format!(
        "$ErrorActionPreference = 'Stop'; \
$k = 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows NT\\Terminal Services'; \
if (-not (Test-Path $k)) {{ New-Item -Path $k -Force | Out-Null }}; \
{set}; \
gpupdate /target:computer /force | Out-Null"
    )
}

/// Aplica [`rdp_disconnect_limit_script`] (solo Windows).
pub fn set_rdp_disconnect_limit(minutes: u32) -> CommandExecResult {
    #[cfg(windows)]
    {
        execute_shell_command("powershell", &rdp_disconnect_limit_script(minutes), 90)
    }
    #[cfg(not(windows))]
    {
        let _ = minutes;
        CommandExecResult {
            ok: false,
            exit_code: -1,
            stdout: String::new(),
            stderr: "solo Windows".into(),
            duration_ms: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rdp_disconnect_limit_script_values() {
        let on = rdp_disconnect_limit_script(30);
        assert!(on.contains("MaxDisconnectionTime -PropertyType DWord -Value 1800000"));
        assert!(on.contains("fSingleSessionPerUser"));
        let off = rdp_disconnect_limit_script(0);
        assert!(off.contains("Remove-ItemProperty"));
        assert!(!off.contains("fSingleSessionPerUser"));
    }

    #[test]
    fn redacts_tokens_and_passwords() {
        let src = "Auth: Bearer abcdef123456789\napi_key=sk-test123456789\npassword=MySecret123\nok line";
        let red = redact_sensitive_text(src);
        assert!(!red.contains("abcdef123456789"));
        assert!(!red.contains("sk-test123456789"));
        assert!(!red.contains("MySecret123"));
        assert!(red.contains("ok line"));
    }

    #[test]
    #[cfg(windows)]
    fn executes_local_shell_command() {
        let res = execute_shell_command("powershell", "Write-Output 'AGENTDESK_RMM_OK'", 10);
        assert!(res.ok);
        assert!(res.stdout.contains("AGENTDESK_RMM_OK"));
    }

    #[test]
    #[cfg(any(windows, target_os = "macos"))]
    fn collect_hardware_resources_has_cpu_ram_and_disks() {
        let hw = collect_hardware_resources();
        assert!(hw.get("cpu").is_some());
        assert!(hw.get("ram").and_then(|r| r.get("total_gb")).and_then(|v| v.as_f64()).unwrap_or(0.0) > 0.0);
        assert!(hw.get("disks").and_then(|d| d.as_array()).map(|a| !a.is_empty()).unwrap_or(false));
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn macos_rmm_collectors_return_valid_json() {
        let inv = collect_inventory();
        assert!(inv["total_ram_gb"].as_f64().unwrap_or(0.0) > 0.0, "{inv}");
        let met = collect_metrics();
        assert!(met["ram_total_mb"].as_f64().unwrap_or(0.0) > 0.0, "{met}");
        let svcs = collect_services();
        assert!(svcs["key_services"].is_array(), "{svcs}");
        let sw = collect_software();
        assert!(sw["software"].is_array(), "{sw}");
        let h = health::collect_health();
        assert_eq!(h["os_family"], "macos", "{h}");
        let prev = preventive::collect_preventive();
        assert_eq!(prev["os_family"], "macos", "{prev}");
    }
}

#[cfg(test)]
mod logs_tests {
    use super::*;

    #[test]
    fn redact_json_keeps_structure() {
        let v = json!({ "a": ["login ok", "password: hunter2"], "b": { "c": "Bearer abcdefghijkl" }, "n": 3 });
        let r = redact_json(v);
        assert_eq!(r["n"], 3);
        assert!(!r.to_string().contains("hunter2"));
        assert!(!r.to_string().contains("abcdefghijkl"));
        assert_eq!(r["a"][0], "login ok");
        assert_eq!(redact_sensitive_text("agentdesk-server.exe"), "agentdesk-server.exe");
        assert!(redact_sensitive_text("key sk-abcdef123456").contains("[REDACTED_TOKEN]"));
    }

    #[test]
    #[ignore]
    fn collect_software_and_services_run() {
        let sw = collect_software();
        let sv = collect_services_full();
        let n_sw = sw["software"].as_array().map_or(0, |a| a.len());
        let n_sv = sv["services"].as_array().map_or(0, |a| a.len());
        println!("software={n_sw} services={n_sv} sample={}", sv["services"][3]);
        assert!(n_sw > 0, "{sw}");
        assert!(n_sv > 0, "{sv}");
    }

    #[test]
    #[ignore]
    fn collect_logs_runs() {
        let v = collect_logs();
        println!("{}", serde_json::to_string_pretty(&v).unwrap());
        assert!(v.get("error").is_none());
    }
}
