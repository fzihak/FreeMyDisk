//! Windows developer runtime management:
//! 1. Background Windows services (`Win32_Service`) with strict backend protection
//!    of critical OS services and RAM attribution.
//! 2. Orphaned AI-agent / IDE / dev runtime processes (`node`, `python`, `uv`,
//!    `bun`, `rust-analyzer`, `tsserver`, MCP servers, dev servers) whose parent
//!    process exited or had its PID reused.
//! 3. Listening TCP ports (native Win32 `GetExtendedTcpTable` IPv4 + IPv6) with
//!    process identity, RAM usage, dev-server hints, and safe 1-click termination.
//!
//! Adapted for FreeMyDisk (GPL-3.0) from `TriptoAfsin/dev-cleaner` (MIT License).

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

// ---------------------------------------------------------------------------
// Shared process safety & Windows process helpers
// ---------------------------------------------------------------------------

const PROTECTED_PROCESS_NAMES: &[&str] = &[
    "system",
    "registry",
    "smss",
    "csrss",
    "wininit",
    "services",
    "lsass",
    "lsaiso",
    "winlogon",
    "fontdrvhost",
    "dwm",
    "svchost",
    "explorer",
    "taskmgr",
    "spoolsv",
    "msmpeng",
    "mpdefendercoreservice",
    "nissrv",
    "securityhealthservice",
    "searchindexer",
    "sihost",
    "ctfmon",
    "runtimebroker",
    "audiodg",
    "conhost",
    "dllhost",
    "dashost",
    "wudfhost",
    "vmmem",
    "vmmemwsl",
    "wslservice",
    "freemydisk",
];

fn normalize_proc_name(name: &str) -> String {
    let lower = name.trim().to_ascii_lowercase();
    lower.strip_suffix(".exe").unwrap_or(&lower).to_string()
}

pub fn is_protected_process(name: &str, pid: u32) -> bool {
    if pid <= 4 {
        return true;
    }
    let base = normalize_proc_name(name);
    PROTECTED_PROCESS_NAMES.contains(&base.as_str())
}

#[derive(Clone, Debug)]
pub struct ProcSnapshot {
    pub pid: u32,
    pub parent: Option<u32>,
    /// Creation timestamp in 100ns ticks (Windows FILETIME) or 0 if inaccessible.
    pub start_ticks: u64,
    pub name: String,
    pub exe: Option<String>,
    pub cmd: String,
    pub memory_bytes: u64,
}

#[cfg(target_os = "windows")]
fn hidden_cmd(prog: &str) -> std::process::Command {
    let mut cmd = std::process::Command::new(prog);
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

#[cfg(target_os = "windows")]
pub fn process_working_set_bytes(pid: u32) -> Option<u64> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

    if pid <= 4 {
        return None;
    }
    // SAFETY: OpenProcess/K32GetProcessMemoryInfo/CloseHandle use valid stack structs and check for null handles.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut pmc: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        pmc.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        let ok = K32GetProcessMemoryInfo(handle, &mut pmc, pmc.cb) != 0;
        CloseHandle(handle);
        ok.then_some(pmc.WorkingSetSize as u64)
    }
}

#[cfg(not(target_os = "windows"))]
pub fn process_working_set_bytes(_pid: u32) -> Option<u64> {
    None
}

#[cfg(target_os = "windows")]
fn query_process_meta(pid: u32) -> (u64, u64, Option<String>) {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    if pid <= 4 {
        return (0, 0, None);
    }
    // SAFETY: All Win32 out-parameters are stack-owned or Vec-owned buffers with exact byte/element lengths.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return (0, 0, None);
        }

        let mut create: FILETIME = std::mem::zeroed();
        let mut exit: FILETIME = std::mem::zeroed();
        let mut kernel: FILETIME = std::mem::zeroed();
        let mut user: FILETIME = std::mem::zeroed();
        let start_ticks =
            if GetProcessTimes(handle, &mut create, &mut exit, &mut kernel, &mut user) != 0 {
                ((create.dwHighDateTime as u64) << 32) | (create.dwLowDateTime as u64)
            } else {
                0
            };

        let mut pmc: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        pmc.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        let mem = if K32GetProcessMemoryInfo(handle, &mut pmc, pmc.cb) != 0 {
            pmc.WorkingSetSize as u64
        } else {
            0
        };

        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let exe = if QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len) != 0 {
            Some(String::from_utf16_lossy(&buf[..len as usize]))
        } else {
            None
        };

        CloseHandle(handle);
        (start_ticks, mem, exe)
    }
}

#[cfg(target_os = "windows")]
fn snapshot_processes_basic() -> Vec<ProcSnapshot> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };

    let mut out = Vec::new();
    // SAFETY: Toolhelp snapshot handle is checked against INVALID_HANDLE_VALUE/null and always closed.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return out;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut entry) != 0 {
            loop {
                let end = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
                let pid = entry.th32ProcessID;
                let parent = (entry.th32ParentProcessID > 0).then_some(entry.th32ParentProcessID);
                let (start_ticks, memory_bytes, exe) = query_process_meta(pid);
                out.push(ProcSnapshot {
                    pid,
                    parent,
                    start_ticks,
                    name,
                    exe,
                    cmd: String::new(),
                    memory_bytes,
                });
                if Process32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
    }
    out
}

#[cfg(not(target_os = "windows"))]
fn snapshot_processes_basic() -> Vec<ProcSnapshot> {
    Vec::new()
}

/// Fetches command lines only for the specific PIDs we care about (e.g. candidate orphans
/// or listening dev ports) in a single fast CIM call.
#[cfg(target_os = "windows")]
fn fetch_command_lines(pids: &[u32]) -> HashMap<u32, String> {
    let mut map = HashMap::new();
    if pids.is_empty() {
        return map;
    }
    let filter = pids
        .iter()
        .take(128)
        .map(|p| format!("ProcessId={p}"))
        .collect::<Vec<_>>()
        .join(" OR ");
    let script = format!(
        "[Console]::OutputEncoding=[System.Text.Encoding]::UTF8; $ErrorActionPreference='SilentlyContinue'; ConvertTo-Json -Compress -InputObject @(Get-CimInstance Win32_Process -Filter \"{filter}\" | Select-Object ProcessId, CommandLine)"
    );
    let Ok(output) = hidden_cmd("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
    else {
        return map;
    };
    if !output.status.success() {
        return map;
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Row {
        process_id: u32,
        command_line: Option<String>,
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    if let Ok(rows) = serde_json::from_str::<Vec<Row>>(stdout.trim()) {
        for r in rows {
            if let Some(cmd) = r.command_line {
                map.insert(r.process_id, cmd);
            }
        }
    }
    map
}

#[cfg(not(target_os = "windows"))]
fn fetch_command_lines(_pids: &[u32]) -> HashMap<u32, String> {
    HashMap::new()
}

/// Ancestor PIDs of the current process (including self) so FreeMyDisk never terminates
/// itself or its parent IDE/shell.
fn self_and_ancestors(procs: &[ProcSnapshot], me: u32) -> HashSet<u32> {
    let by_pid: HashMap<u32, Option<u32>> = procs.iter().map(|p| (p.pid, p.parent)).collect();
    let mut protected = HashSet::new();
    let mut cur = Some(me);
    for _ in 0..16 {
        let Some(pid) = cur else { break };
        if !protected.insert(pid) {
            break;
        }
        cur = by_pid.get(&pid).copied().flatten();
    }
    protected
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminateResult {
    pub terminated: Vec<u32>,
    pub refused: Vec<String>,
}

/// Safely terminates user-selected non-system PIDs (used by Orphan Hunter and Port Manager).
pub fn terminate_dev_pids(pids: &[u32]) -> TerminateResult {
    let procs = snapshot_processes_basic();
    let by_pid: HashMap<u32, &ProcSnapshot> = procs.iter().map(|p| (p.pid, p)).collect();
    let ancestors = self_and_ancestors(&procs, std::process::id());

    let mut terminated = Vec::new();
    let mut refused = Vec::new();

    for &pid in pids {
        if pid <= 4 || ancestors.contains(&pid) {
            refused.push(format!(
                "PID {pid}: system or ancestor process is protected"
            ));
            continue;
        }
        if let Some(info) = by_pid.get(&pid) {
            if is_protected_process(&info.name, pid) {
                refused.push(format!(
                    "{} (PID {pid}): protected system process",
                    info.name
                ));
                continue;
            }
        }
        #[cfg(target_os = "windows")]
        {
            use windows_sys::Win32::Foundation::CloseHandle;
            use windows_sys::Win32::System::Threading::{
                OpenProcess, TerminateProcess, PROCESS_TERMINATE,
            };
            // SAFETY: Handle is checked for null and always closed; protected/system PIDs were filtered above.
            unsafe {
                let handle = OpenProcess(PROCESS_TERMINATE, 0, pid);
                if handle.is_null() {
                    refused.push(format!(
                        "PID {pid}: access denied (administrator privileges required or process already exited)"
                    ));
                    continue;
                }
                let ok = TerminateProcess(handle, 1) != 0;
                CloseHandle(handle);
                if ok {
                    terminated.push(pid);
                } else {
                    refused.push(format!("PID {pid}: Windows refused process termination"));
                }
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            refused.push(format!("PID {pid}: unsupported platform"));
        }
    }

    TerminateResult {
        terminated,
        refused,
    }
}

// ---------------------------------------------------------------------------
// 1. Orphaned AI-Agent & Dev Runtime Processes
// ---------------------------------------------------------------------------

const DEV_RUNTIMES: &[&str] = &[
    "node",
    "bun",
    "deno",
    "python",
    "python3",
    "pythonw",
    "py",
    "uv",
    "uvx",
    "java",
    "javaw",
    "dotnet",
    "go",
    "esbuild",
    "ruby",
    "php",
    "rust-analyzer",
    "gopls",
    "clangd",
    "tsserver",
    "npx",
    "pnpm",
    "yarn",
    "npm",
    "cargo",
    "tsx",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DevOrphanProcess {
    pub pid: u32,
    pub name: String,
    /// "mcp", "lsp", "dev", or "other".
    pub group: String,
    pub memory_bytes: u64,
    pub cmd: String,
    pub why: String,
    pub protected: bool,
}

pub fn orphan_reason(
    p: &ProcSnapshot,
    by_pid: &HashMap<u32, &ProcSnapshot>,
) -> Option<&'static str> {
    let base = normalize_proc_name(&p.name);
    if !DEV_RUNTIMES.contains(&base.as_str()) {
        return None;
    }
    let parent = p.parent?;
    match by_pid.get(&parent) {
        None => Some("Parent process exited"),
        Some(q) if p.start_ticks > 0 && q.start_ticks > p.start_ticks => {
            Some("Parent process exited (PID reused)")
        }
        Some(_) => None,
    }
}

pub fn classify_orphan_group(cmd: &str, name: &str) -> &'static str {
    let c = format!("{} {}", name.to_ascii_lowercase(), cmd.to_ascii_lowercase());
    let has = |xs: &[&str]| xs.iter().any(|x| c.contains(x));
    if has(&[
        "mcp",
        "@modelcontextprotocol",
        "claude",
        "codex",
        "anthropic",
        "antigravity",
    ]) {
        "mcp"
    } else if has(&[
        "tsserver",
        "typescript-language-server",
        "eslintserver",
        "eslint_d",
        "pyright",
        "pylance",
        "basedpyright",
        "rust-analyzer",
        "gopls",
        "jdtls",
        "language-server",
        "languageserver",
        "langserver",
        "volar",
        "vue-language",
        "tailwindcss-language",
        "omnisharp",
        "clangd",
        ".vscode",
        ".cursor",
        "server-node",
        "lsp",
    ]) {
        "lsp"
    } else if has(&[
        "vite",
        "next dev",
        "next-server",
        "next\\dist",
        "next/dist",
        "webpack",
        "nodemon",
        "tsx watch",
        "ts-node-dev",
        "uvicorn",
        "flask",
        "runserver",
        "astro",
        "nuxt",
        "remix",
        "turbo",
        "storybook",
        "vitest",
        "jest",
        "parcel",
        "rollup",
        "esbuild",
        "gunicorn",
        "--watch",
        "dev-server",
        "react-scripts",
        "expo",
        "metro",
    ]) {
        "dev"
    } else {
        "other"
    }
}

fn shorten_cmd(cmd: &str) -> String {
    let home = std::env::var("USERPROFILE").unwrap_or_default();
    let mut s = if home.len() > 3 {
        cmd.replace(&home, "~")
    } else {
        cmd.to_string()
    };
    s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() > 220 {
        s = s.chars().take(219).collect::<String>() + "…";
    }
    s
}

pub fn find_orphans_in(procs: &[ProcSnapshot], me: u32) -> Vec<DevOrphanProcess> {
    let by_pid: HashMap<u32, &ProcSnapshot> = procs.iter().map(|p| (p.pid, p)).collect();
    let ancestors = self_and_ancestors(procs, me);

    let mut out: Vec<DevOrphanProcess> = procs
        .iter()
        .filter(|p| p.pid > 4 && !ancestors.contains(&p.pid))
        .filter_map(|p| {
            let why = orphan_reason(p, &by_pid)?;
            let clean_name = p
                .name
                .strip_suffix(".exe")
                .or_else(|| p.name.strip_suffix(".EXE"))
                .unwrap_or(&p.name)
                .to_string();
            let raw_cmd = if !p.cmd.is_empty() {
                p.cmd.as_str()
            } else if let Some(ref exe) = p.exe {
                exe.as_str()
            } else {
                p.name.as_str()
            };
            let protected = is_protected_process(&clean_name, p.pid);
            Some(DevOrphanProcess {
                pid: p.pid,
                group: classify_orphan_group(raw_cmd, &clean_name).to_string(),
                memory_bytes: p.memory_bytes,
                cmd: shorten_cmd(raw_cmd),
                why: why.to_string(),
                protected,
                name: clean_name,
            })
        })
        .collect();

    out.sort_by(|a, b| {
        let rank = |g: &str| match g {
            "mcp" => 0,
            "lsp" => 1,
            "dev" => 2,
            _ => 3,
        };
        rank(&a.group)
            .cmp(&rank(&b.group))
            .then_with(|| b.memory_bytes.cmp(&a.memory_bytes))
    });
    out
}

pub fn list_dev_orphans() -> Vec<DevOrphanProcess> {
    let mut procs = snapshot_processes_basic();
    let by_pid: HashMap<u32, &ProcSnapshot> = procs.iter().map(|p| (p.pid, p)).collect();
    let candidate_pids: Vec<u32> = procs
        .iter()
        .filter(|p| orphan_reason(p, &by_pid).is_some())
        .map(|p| p.pid)
        .collect();

    if !candidate_pids.is_empty() {
        let cmds = fetch_command_lines(&candidate_pids);
        for p in &mut procs {
            if let Some(cmd) = cmds.get(&p.pid) {
                p.cmd = cmd.clone();
            }
        }
    }

    find_orphans_in(&procs, std::process::id())
}

// ---------------------------------------------------------------------------
// 2. TCP Dev Ports (native Win32 GetExtendedTcpTable IPv4 + IPv6)
// ---------------------------------------------------------------------------

const COMMON_DEV_PORTS: &[u16] = &[
    3000, 3001, 4173, 4200, 5000, 5173, 5174, 5432, 5672, 6379, 8000, 8080, 8081, 8443, 8888, 9000,
    9229, 11434, 27017, 3306,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PortState {
    InUse,
    Free,
    System,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TcpPortEntry {
    pub port: u16,
    pub state: PortState,
    pub pid: Option<u32>,
    pub process: Option<String>,
    pub addresses: Vec<String>,
    pub memory_bytes: Option<u64>,
    pub exe: Option<String>,
    pub cmd: Option<String>,
    pub hint: Option<String>,
    pub common: bool,
}

struct TcpListenerRow {
    port: u16,
    addr: String,
    pid: u32,
}

fn port_hint(name: &str, cmd: &str, port: u16) -> Option<String> {
    let c = cmd.to_ascii_lowercase();
    for (needle, label) in [
        ("vite", "Vite Dev Server"),
        ("next", "Next.js"),
        ("uvicorn", "Uvicorn / FastAPI"),
        ("ollama", "Ollama LLM"),
        ("postgres", "PostgreSQL"),
        ("redis", "Redis"),
        ("mongod", "MongoDB"),
        ("mysqld", "MySQL"),
        ("webpack", "Webpack"),
        ("storybook", "Storybook"),
        ("jupyter", "Jupyter"),
        ("mcp", "MCP Server"),
    ] {
        if c.contains(needle) {
            return Some(label.to_string());
        }
    }
    match normalize_proc_name(name).as_str() {
        "ollama" | "ollama_llama_server" => return Some("Ollama LLM".into()),
        "postgres" => return Some("PostgreSQL".into()),
        "mysqld" => return Some("MySQL".into()),
        "mongod" => return Some("MongoDB".into()),
        "redis-server" => return Some("Redis".into()),
        "docker-proxy" | "com.docker.backend" => return Some("Docker".into()),
        "node" | "bun" | "deno" => return Some("JS/TS Server".into()),
        "python" | "python3" | "uv" => return Some("Python Server".into()),
        _ => {}
    }
    let by_port = match port {
        3000 | 3001 => Some("Next.js / React / Node"),
        4173 | 5173 | 5174 => Some("Vite"),
        4200 => Some("Angular"),
        5000 => Some("Flask / ASP.NET"),
        5432 => Some("PostgreSQL"),
        6379 => Some("Redis"),
        3306 => Some("MySQL"),
        8000 => Some("FastAPI / Django"),
        8080 | 8081 => Some("HTTP / Dev API"),
        9229 => Some("Node Inspector"),
        11434 => Some("Ollama"),
        27017 => Some("MongoDB"),
        _ => None,
    };
    by_port.map(String::from)
}

#[cfg(target_os = "windows")]
fn enumerate_tcp_listeners() -> Vec<TcpListenerRow> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCP6TABLE_OWNER_PID, MIB_TCPTABLE_OWNER_PID,
        TCP_TABLE_OWNER_PID_LISTENER,
    };
    use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};

    // SAFETY: Caller passes AF_INET or AF_INET6; returned buffer is u32-aligned and sized by GetExtendedTcpTable.
    unsafe fn query_table(family: u32) -> Option<Vec<u32>> {
        let mut size: u32 = 0;
        GetExtendedTcpTable(
            std::ptr::null_mut(),
            &mut size,
            0,
            family,
            TCP_TABLE_OWNER_PID_LISTENER,
            0,
        );
        for _ in 0..4 {
            if size == 0 {
                return None;
            }
            let mut buf = vec![0u32; (size as usize).div_ceil(4)];
            match GetExtendedTcpTable(
                buf.as_mut_ptr().cast(),
                &mut size,
                0,
                family,
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            ) {
                0 => return Some(buf),
                122 => continue, // ERROR_INSUFFICIENT_BUFFER
                _ => return None,
            }
        }
        None
    }

    let mut out = Vec::new();
    // SAFETY: Buffers returned by query_table are laid out by Windows as MIB_TCP{,6}TABLE_OWNER_PID.
    unsafe {
        if let Some(buf) = query_table(AF_INET as u32) {
            let table = &*(buf.as_ptr() as *const MIB_TCPTABLE_OWNER_PID);
            for row in std::slice::from_raw_parts(table.table.as_ptr(), table.dwNumEntries as usize)
            {
                out.push(TcpListenerRow {
                    port: u16::from_be(row.dwLocalPort as u16),
                    addr: std::net::Ipv4Addr::from(u32::from_be(row.dwLocalAddr)).to_string(),
                    pid: row.dwOwningPid,
                });
            }
        }
        if let Some(buf) = query_table(AF_INET6 as u32) {
            let table = &*(buf.as_ptr() as *const MIB_TCP6TABLE_OWNER_PID);
            for row in std::slice::from_raw_parts(table.table.as_ptr(), table.dwNumEntries as usize)
            {
                out.push(TcpListenerRow {
                    port: u16::from_be(row.dwLocalPort as u16),
                    addr: std::net::Ipv6Addr::from(row.ucLocalAddr).to_string(),
                    pid: row.dwOwningPid,
                });
            }
        }
    }
    out
}

#[cfg(not(target_os = "windows"))]
fn enumerate_tcp_listeners() -> Vec<TcpListenerRow> {
    Vec::new()
}

pub fn list_tcp_dev_ports(include_all_listening: bool) -> Vec<TcpPortEntry> {
    let listeners = enumerate_tcp_listeners();
    let procs = snapshot_processes_basic();
    let by_pid: HashMap<u32, &ProcSnapshot> = procs.iter().map(|p| (p.pid, p)).collect();

    let mut by_port: BTreeMap<u16, (u32, Vec<String>)> = BTreeMap::new();
    for l in listeners {
        let entry = by_port.entry(l.port).or_insert((l.pid, Vec::new()));
        if !entry.1.contains(&l.addr) {
            entry.1.push(l.addr);
        }
    }

    let interesting_pids: Vec<u32> = by_port
        .iter()
        .filter(|(&port, _)| include_all_listening || COMMON_DEV_PORTS.contains(&port))
        .map(|(_, (pid, _))| *pid)
        .filter(|&pid| pid > 4)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let cmds = fetch_command_lines(&interesting_pids);

    let mut out: HashMap<u16, TcpPortEntry> = HashMap::new();
    for (&port, (pid, addrs)) in &by_port {
        let common = COMMON_DEV_PORTS.contains(&port);
        if !include_all_listening && !common {
            continue;
        }
        let proc_info = by_pid.get(pid);
        let name = proc_info.map(|p| {
            p.name
                .strip_suffix(".exe")
                .or_else(|| p.name.strip_suffix(".EXE"))
                .unwrap_or(&p.name)
                .to_string()
        });
        let system = *pid <= 4
            || name
                .as_deref()
                .is_some_and(|n| is_protected_process(n, *pid));
        let cmd = cmds.get(pid).map(|c| shorten_cmd(c));
        let hint = port_hint(
            name.as_deref().unwrap_or(""),
            cmd.as_deref().unwrap_or(""),
            port,
        );
        out.insert(
            port,
            TcpPortEntry {
                port,
                state: if system {
                    PortState::System
                } else {
                    PortState::InUse
                },
                pid: Some(*pid),
                process: name,
                addresses: addrs.clone(),
                memory_bytes: proc_info.map(|p| p.memory_bytes),
                exe: proc_info.and_then(|p| p.exe.clone()),
                cmd,
                hint,
                common,
            },
        );
    }

    for &port in COMMON_DEV_PORTS {
        out.entry(port).or_insert(TcpPortEntry {
            port,
            state: PortState::Free,
            pid: None,
            process: None,
            addresses: Vec::new(),
            memory_bytes: None,
            exe: None,
            cmd: None,
            hint: port_hint("", "", port),
            common: true,
        });
    }

    let mut list: Vec<TcpPortEntry> = out.into_values().collect();
    list.sort_by_key(|e| {
        (
            match e.state {
                PortState::InUse => 0,
                PortState::System => 1,
                PortState::Free => 2,
            },
            e.port,
        )
    });
    list
}

// ---------------------------------------------------------------------------
// 3. Background Windows Services (`Win32_Service`) with protected guard
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowsServiceItem {
    pub name: String,
    pub display_name: String,
    pub description: String,
    /// "running", "stopped", "starting", "stopping", "paused", "unknown"
    pub state: String,
    /// "auto", "delayed", "manual", "disabled", "unknown"
    pub start_type: String,
    pub pid: Option<u32>,
    pub memory_bytes: Option<u64>,
    pub path: String,
    pub account: String,
    /// "protected", "dev", "optional", "unknown"
    pub verdict: String,
    pub reason: String,
    pub can_change: bool,
    pub needs_admin: bool,
}

const PROTECTED_SERVICES: &[(&str, &str)] = &[
    (
        "RpcSs",
        "Remote Procedure Call (RPC) — core Windows dependency",
    ),
    ("RpcEptMapper", "RPC Endpoint Mapper"),
    ("DcomLaunch", "DCOM Server Process Launcher"),
    ("LSM", "Local Session Manager"),
    ("SamSs", "Security Accounts Manager"),
    ("Winmgmt", "Windows Management Instrumentation (WMI)"),
    ("EventLog", "Windows Event Log"),
    ("PlugPlay", "Plug and Play"),
    ("Power", "Windows Power Management"),
    ("ProfSvc", "User Profile Service"),
    ("Schedule", "Task Scheduler"),
    ("Dhcp", "DHCP Client"),
    ("Dnscache", "DNS Client"),
    ("nsi", "Network Store Interface Service"),
    ("BFE", "Base Filtering Engine (Firewall)"),
    ("mpssvc", "Windows Defender Firewall"),
    ("WinDefend", "Microsoft Defender Antivirus"),
    ("WdNisSvc", "Microsoft Defender Network Inspection"),
    ("SecurityHealthService", "Windows Security Service"),
    ("wscsvc", "Security Center"),
    ("CryptSvc", "Cryptographic Services"),
    ("gpsvc", "Group Policy Client"),
    ("AudioSrv", "Windows Audio"),
    ("AudioEndpointBuilder", "Windows Audio Endpoint Builder"),
    ("UserManager", "User Manager"),
    ("CoreMessagingRegistrar", "CoreMessaging"),
    (
        "BrokerInfrastructure",
        "Background Tasks Infrastructure Service",
    ),
    ("SystemEventsBroker", "System Events Broker"),
    ("StateRepository", "State Repository Service"),
    ("TimeBrokerSvc", "Time Broker"),
    ("LanmanWorkstation", "Workstation (SMB / network shares)"),
    ("TrustedInstaller", "Windows Modules Installer"),
    ("msiserver", "Windows Installer (MSI)"),
    ("KeyIso", "CNG Key Isolation"),
    ("VaultSvc", "Credential Manager"),
    ("Wcmsvc", "Windows Connection Manager"),
    ("netprofm", "Network List Service"),
    ("NlaSvc", "Network Location Awareness"),
    ("Appinfo", "Application Information (UAC)"),
    ("BITS", "Background Intelligent Transfer Service"),
    ("wuauserv", "Windows Update"),
    ("UsoSvc", "Update Orchestrator Service"),
    ("WaaSMedicSvc", "Windows Update Medic Service"),
    ("EFS", "Encrypting File System"),
    ("Themes", "Themes"),
    ("ShellHWDetection", "Shell Hardware Detection"),
    ("FontCache", "Windows Font Cache Service"),
    ("DeviceInstall", "Device Install Service"),
    ("DsmSvc", "Device Setup Manager"),
    ("Netman", "Network Connections"),
    ("WlanSvc", "WLAN AutoConfig (Wi-Fi)"),
    ("EventSystem", "COM+ Event System"),
    ("SENS", "System Event Notification Service"),
    ("sppsvc", "Software Protection"),
    ("camsvc", "Capability Access Manager Service"),
    ("AppXSvc", "AppX Deployment Service"),
    ("ClipSVC", "Client License Service"),
    ("TokenBroker", "Web Account Manager"),
    ("WpnService", "Windows Push Notifications System Service"),
    (
        "vmcompute",
        "Hyper-V Host Compute Service (WSL / containers)",
    ),
    ("LxssManager", "Windows Subsystem for Linux"),
    ("WSLService", "WSL Service"),
    ("hns", "Host Network Service (containers)"),
    ("vmms", "Hyper-V Virtual Machine Management"),
];

const DEV_SERVICES: &[(&str, &str)] = &[
    (
        "postgresql*",
        "PostgreSQL database server — set to Manual if not needed daily",
    ),
    ("MySQL*", "MySQL database server"),
    ("mariadb*", "MariaDB database server"),
    ("MongoDB*", "MongoDB database server"),
    ("Redis*", "Redis server"),
    ("Memurai*", "Memurai Redis-compatible server"),
    ("MSSQLSERVER", "SQL Server"),
    ("MSSQL$*", "SQL Server named instance"),
    ("SQLSERVERAGENT", "SQL Server Agent"),
    ("SQLBrowser", "SQL Server Browser"),
    ("SQLTELEMETRY*", "SQL Server Telemetry"),
    ("OracleService*", "Oracle Database service"),
    ("elasticsearch*", "Elasticsearch"),
    ("RabbitMQ*", "RabbitMQ message broker"),
    ("Jenkins", "Jenkins CI server"),
    ("com.docker.service", "Docker Desktop service"),
    ("docker", "Docker Engine"),
    ("nginx", "nginx web server"),
    ("Apache*", "Apache HTTP server"),
    ("W3SVC", "IIS Web Publishing Service"),
    ("VMware*", "VMware background service"),
    ("VMAuthdService", "VMware Authorization Service"),
    ("VBoxSDS", "VirtualBox System Service"),
    ("ollama*", "Ollama local LLM server"),
    ("grafana*", "Grafana"),
    ("prometheus", "Prometheus"),
    ("minio", "MinIO object storage"),
    ("tomcat*", "Apache Tomcat server"),
    ("gitlab-runner", "GitLab Runner"),
];

const OPTIONAL_SERVICES: &[(&str, &str)] = &[
    ("DiagTrack", "Connected User Experiences and Telemetry"),
    (
        "dmwappushservice",
        "Device Management WAP Push Routing Service",
    ),
    ("MapsBroker", "Downloaded Maps Manager"),
    ("RetailDemo", "Retail Demo Service"),
    ("Fax", "Windows Fax Service"),
    ("XblAuthManager", "Xbox Live Auth Manager"),
    ("XblGameSave", "Xbox Live Game Save"),
    ("XboxNetApiSvc", "Xbox Live Networking Service"),
    ("XboxGipSvc", "Xbox Accessory Management Service"),
    (
        "WMPNetworkSvc",
        "Windows Media Player Network Sharing Service",
    ),
    ("wisvc", "Windows Insider Service"),
    ("PhoneSvc", "Phone Service"),
    ("lfsvc", "Geolocation Service"),
    (
        "Spooler",
        "Print Spooler (disable only if you do not use a printer)",
    ),
    ("edgeupdate", "Microsoft Edge Update Service"),
    ("edgeupdatem", "Microsoft Edge Update Service (manual)"),
    ("gupdate", "Google Update Service"),
    ("gupdatem", "Google Update Service (manual)"),
    ("GoogleUpdater*", "Google Updater Service"),
    ("AdobeARMservice", "Adobe Acrobat Update Service"),
    ("AGSService", "Adobe Genuine Software Integrity Service"),
    ("AdobeUpdateService", "Adobe Update Service"),
    ("Steam Client Service", "Steam Client Service"),
    ("EABackgroundService", "EA Background Service"),
    ("EpicOnlineServices", "Epic Online Services"),
    ("NahimicService", "Nahimic audio effects service"),
    ("SupportAssistAgent", "Dell SupportAssist Agent"),
    ("LenovoVantageService", "Lenovo Vantage Service"),
];

fn match_service_pattern(table: &[(&str, &'static str)], name: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    for (pat, reason) in table {
        let p = pat.to_ascii_lowercase();
        if let Some(prefix) = p.strip_suffix('*') {
            if lower.starts_with(prefix) {
                return Some(*reason);
            }
        } else if lower == p {
            return Some(*reason);
        }
    }
    None
}

pub fn classify_service(name: &str, display_name: &str) -> (&'static str, &'static str) {
    for (table, verdict) in [
        (PROTECTED_SERVICES, "protected"),
        (DEV_SERVICES, "dev"),
        (OPTIONAL_SERVICES, "optional"),
    ] {
        if let Some(reason) = match_service_pattern(table, name)
            .or_else(|| match_service_pattern(table, display_name))
        {
            return (verdict, reason);
        }
    }
    ("unknown", "")
}

pub fn finalize_services(
    mut items: Vec<WindowsServiceItem>,
    memory_of: impl Fn(u32) -> Option<u64>,
) -> Vec<WindowsServiceItem> {
    // Services sharing one PID (svchost.exe) do not get attributed the host's full RAM.
    let mut pid_counts: HashMap<u32, usize> = HashMap::new();
    for s in &items {
        if let Some(pid) = s.pid.filter(|p| *p > 0) {
            *pid_counts.entry(pid).or_default() += 1;
        }
    }
    for s in &mut items {
        let (verdict, reason) = classify_service(&s.name, &s.display_name);
        s.verdict = verdict.to_string();
        s.can_change = verdict != "protected";
        if s.reason.is_empty() {
            s.reason = reason.to_string();
        }
        s.memory_bytes = s
            .pid
            .filter(|p| *p > 0 && pid_counts.get(p) == Some(&1))
            .and_then(&memory_of);
    }
    items.sort_by(|a, b| {
        let rank = |v: &str| match v {
            "dev" => 0,
            "optional" => 1,
            "unknown" => 2,
            _ => 3,
        };
        (a.state != "running")
            .cmp(&(b.state != "running"))
            .then_with(|| rank(&a.verdict).cmp(&rank(&b.verdict)))
            .then_with(|| {
                a.display_name
                    .to_ascii_lowercase()
                    .cmp(&b.display_name.to_ascii_lowercase())
            })
    });
    items
}

#[cfg(target_os = "windows")]
pub fn list_windows_services() -> Vec<WindowsServiceItem> {
    const SCRIPT: &str = "[Console]::OutputEncoding=[System.Text.Encoding]::UTF8; $ErrorActionPreference='SilentlyContinue'; ConvertTo-Json -Compress -InputObject @(Get-CimInstance Win32_Service | Select-Object Name, DisplayName, Description, State, StartMode, DelayedAutoStart, ProcessId, PathName, StartName)";

    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Raw {
        name: String,
        display_name: Option<String>,
        description: Option<String>,
        state: Option<String>,
        start_mode: Option<String>,
        delayed_auto_start: Option<bool>,
        process_id: Option<u32>,
        path_name: Option<String>,
        start_name: Option<String>,
    }

    let Ok(output) = hidden_cmd("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let raw: Vec<Raw> = serde_json::from_str(text.trim()).unwrap_or_default();
    let is_admin = freemydisk_platform::windows::is_elevated_windows();

    let items: Vec<WindowsServiceItem> = raw
        .into_iter()
        .map(|r| {
            let display_name = r
                .display_name
                .filter(|d| !d.trim().is_empty())
                .unwrap_or_else(|| r.name.clone());
            let state = match r.state.as_deref() {
                Some("Running") => "running",
                Some("Stopped") => "stopped",
                Some("Start Pending") => "starting",
                Some("Stop Pending") => "stopping",
                Some("Paused") => "paused",
                _ => "unknown",
            }
            .to_string();
            let start_type = match (r.start_mode.as_deref(), r.delayed_auto_start) {
                (Some("Auto"), Some(true)) => "delayed",
                (Some("Auto"), _) => "auto",
                (Some("Manual"), _) => "manual",
                (Some("Disabled"), _) => "disabled",
                _ => "unknown",
            }
            .to_string();
            WindowsServiceItem {
                name: r.name,
                display_name,
                description: r.description.unwrap_or_default(),
                state,
                start_type,
                pid: r.process_id.filter(|p| *p > 0),
                memory_bytes: None,
                path: r.path_name.unwrap_or_default(),
                account: r.start_name.unwrap_or_default(),
                verdict: String::new(),
                reason: String::new(),
                can_change: false,
                needs_admin: !is_admin,
            }
        })
        .collect();

    finalize_services(items, process_working_set_bytes)
}

#[cfg(not(target_os = "windows"))]
pub fn list_windows_services() -> Vec<WindowsServiceItem> {
    Vec::new()
}

#[cfg(target_os = "windows")]
fn ps_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// Validates and applies a safe service action:
/// `"start" | "stop" | "restart" | "auto" | "delayed" | "manual" | "disabled"`.
/// Refuses protected services at the backend level regardless of UI state.
pub fn act_windows_service(name: &str, action: &str) -> Result<WindowsServiceItem, String> {
    if !matches!(
        action,
        "start" | "stop" | "restart" | "auto" | "delayed" | "manual" | "disabled"
    ) {
        return Err(format!("Unknown service action: {action}"));
    }
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed
            .chars()
            .any(|c| c.is_control() || matches!(c, '"' | '`' | '$' | ';' | '|' | '&'))
    {
        return Err("Invalid service name".into());
    }

    let all = list_windows_services();
    let svc = all
        .into_iter()
        .find(|s| s.name.eq_ignore_ascii_case(trimmed))
        .ok_or_else(|| "Service not found — refresh the list and try again".to_string())?;
    if !svc.can_change {
        return Err(format!(
            "Service '{}' is protected for Windows stability and cannot be changed",
            svc.display_name
        ));
    }

    #[cfg(target_os = "windows")]
    {
        let q = ps_single_quote(&svc.name);
        let body = match action {
            "start" => format!("Start-Service -Name {q}"),
            "stop" => format!("Stop-Service -Name {q} -Force"),
            "restart" => format!("Restart-Service -Name {q} -Force"),
            "auto" => format!("& sc.exe config {q} start= auto | Out-Null"),
            "delayed" => format!("& sc.exe config {q} start= delayed-auto | Out-Null"),
            "manual" => format!("& sc.exe config {q} start= demand | Out-Null"),
            "disabled" => format!(
                "& sc.exe config {q} start= disabled | Out-Null; Stop-Service -Name {q} -Force -ErrorAction SilentlyContinue"
            ),
            _ => return Err("Unknown service action".into()),
        };

        let script = format!("$ErrorActionPreference='Stop'; {body}");
        let ok = if freemydisk_platform::windows::is_elevated_windows() {
            hidden_cmd("powershell")
                .args(["-NoProfile", "-NonInteractive", "-Command", &script])
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
        } else {
            let encoded = encode_ps_utf16le_base64(&script);
            let launcher = format!(
                "$p = Start-Process powershell -ArgumentList @('-NoProfile','-NonInteractive','-EncodedCommand','{encoded}') -Verb RunAs -PassThru -Wait; exit $p.ExitCode"
            );
            hidden_cmd("powershell")
                .args(["-NoProfile", "-NonInteractive", "-Command", &launcher])
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
        };

        if !ok {
            return Err("Operation cancelled (UAC) or rejected by Windows.".into());
        }
        list_windows_services()
            .into_iter()
            .find(|x| x.name.eq_ignore_ascii_case(&svc.name))
            .ok_or_else(|| "Change applied, but failed to reload updated service state".into())
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err("Windows service control is only supported on Windows".into())
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn encode_ps_utf16le_base64(script: &str) -> String {
    let bytes: Vec<u8> = script
        .encode_utf16()
        .flat_map(|u| u.to_le_bytes())
        .collect();
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_proc(pid: u32, parent: Option<u32>, start: u64, name: &str, cmd: &str) -> ProcSnapshot {
        ProcSnapshot {
            pid,
            parent,
            start_ticks: start,
            name: name.to_string(),
            exe: None,
            cmd: cmd.to_string(),
            memory_bytes: 50 * 1024 * 1024,
        }
    }

    #[test]
    fn windows_orphans_detect_missing_and_reused_parent_and_group_correctly() {
        let procs = vec![
            mk_proc(100, Some(1), 10, "Code.exe", "code"),
            mk_proc(200, Some(100), 20, "node.exe", "node tsserver.js"),
            mk_proc(
                300,
                Some(999),
                20,
                "node.exe",
                "node @modelcontextprotocol/server.js",
            ),
            mk_proc(
                400,
                Some(500),
                20,
                "python.exe",
                "python -m uvicorn app:app",
            ),
            mk_proc(500, Some(1), 50, "cmd.exe", "cmd"),
            mk_proc(600, Some(999), 20, "notepad.exe", "notepad"),
            mk_proc(700, Some(999), 20, "rust-analyzer.exe", "rust-analyzer"),
        ];
        let orphans = find_orphans_in(&procs, 1);
        let pids: Vec<u32> = orphans.iter().map(|o| o.pid).collect();
        assert_eq!(pids.len(), 3);
        assert!(pids.contains(&300));
        assert!(pids.contains(&400));
        assert!(pids.contains(&700));
        assert_eq!(orphans.iter().find(|o| o.pid == 300).unwrap().group, "mcp");
        assert_eq!(orphans.iter().find(|o| o.pid == 700).unwrap().group, "lsp");
        assert_eq!(orphans.iter().find(|o| o.pid == 400).unwrap().group, "dev");
        assert!(orphans
            .iter()
            .find(|o| o.pid == 400)
            .unwrap()
            .why
            .contains("PID reused"));
    }

    #[test]
    fn protected_services_are_locked_and_shared_pid_ram_is_omitted() {
        let mk = |name: &str, pid: u32| WindowsServiceItem {
            name: name.to_string(),
            display_name: name.to_string(),
            description: String::new(),
            state: "running".into(),
            start_type: "auto".into(),
            pid: Some(pid),
            memory_bytes: None,
            path: String::new(),
            account: String::new(),
            verdict: String::new(),
            reason: String::new(),
            can_change: false,
            needs_admin: false,
        };
        let list = finalize_services(
            vec![
                mk("WinDefend", 77),
                mk("RpcSs", 77),
                mk("postgresql-x64-16", 88),
                mk("DiagTrack", 99),
            ],
            |_| Some(123_456),
        );
        let get = |n: &str| list.iter().find(|s| s.name == n).unwrap();
        assert!(!get("WinDefend").can_change);
        assert_eq!(get("WinDefend").verdict, "protected");
        assert!(get("WinDefend").memory_bytes.is_none());
        assert_eq!(get("postgresql-x64-16").verdict, "dev");
        assert!(get("postgresql-x64-16").can_change);
        assert_eq!(get("postgresql-x64-16").memory_bytes, Some(123_456));
        assert_eq!(get("DiagTrack").verdict, "optional");
    }

    #[test]
    fn protected_pids_are_refused() {
        let res = terminate_dev_pids(&[0, 4, std::process::id()]);
        assert!(res.terminated.is_empty());
        assert_eq!(res.refused.len(), 3);
    }

    #[test]
    fn invalid_service_action_is_rejected() {
        assert!(act_windows_service("WinDefend", "delete").is_err());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn tcp_listener_enumeration_succeeds_on_windows() {
        let entries = list_tcp_dev_ports(false);
        assert!(entries.len() >= COMMON_DEV_PORTS.len());
    }
}
