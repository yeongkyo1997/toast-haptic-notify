// Claude Code 알림 (Windows): 토스트를 띄우고, 누르면 Claude Code 탭/창으로 이동하고, MX Master 4를 진동시킨다.
//
//   toast-haptic-notify notify <Stop|Notification|Question> [--seconds 15]   훅 입력(JSON)을 stdin으로 받는다
//   toast-haptic-notify haptic [파형 이름]                                     기본 COMPLETED
//   toast-haptic-notify focus claude-focus:<claude.exe PID>/<창 핸들>          토스트를 눌렀을 때 실행된다
//   toast-haptic-notify register                                               claude-focus: 주소를 HKCU에 등록한다
//
// 콘솔 창이 깜빡이지 않도록 GUI 프로그램으로 빌드한다. 훅이 넘긴 stdin/stdout 파이프는 그대로 쓸 수 있다.
#![windows_subsystem = "windows"]

mod haptic;
mod win;

use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

use windows::Data::Xml::Dom::XmlDocument;
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_SZ, RegCloseKey, RegCreateKeyExW,
    RegGetValueW, RegSetValueExW,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::core::{HSTRING, PCWSTR};

// 토스트는 PowerShell의 앱 ID를 빌려 쓴다. 따로 등록할 필요가 없다.
const APP_ID: &str = r"{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe";
const PROTOCOL_KEY: &str = r"Software\Classes\claude-focus";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("");
    let rest = args.get(1..).unwrap_or(&[]);
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let code = match cmd {
        "notify" => notify(rest),
        "haptic" => haptic_cmd(rest),
        "focus" => focus(rest.first().map(String::as_str).unwrap_or("")),
        "register" => register(),
        _ => {
            println!("usage: toast-haptic-notify notify|haptic|focus|register ...");
            2
        }
    };
    std::process::exit(code);
}

// ---------------------------------------------------------------- haptic

/// 진동은 부가 기능이다. 장치가 없거나 실패해도 훅 오류로 보이지 않게 정상 종료한다.
fn haptic_cmd(args: &[String]) -> i32 {
    let name = args.first().map(String::as_str).unwrap_or("COMPLETED");
    let Some(wave) = haptic::waveform(name) else {
        println!("unknown waveform: {name}");
        return 2;
    };
    match haptic::play(wave) {
        Ok(haptic::Outcome::Played) => println!("played {}", name.to_ascii_uppercase()),
        Ok(haptic::Outcome::NoDevice) => println!("skipped: MX Master HID++ interface not found"),
        Ok(haptic::Outcome::NoHaptic) => println!("skipped: device has no haptic feature (0x19B0)"),
        Err(e) => println!("skipped: {e}"),
    }
    0
}

// ---------------------------------------------------------------- notify

/// Claude Code가 떠 있는 곳
enum Host {
    /// Windows Terminal 탭 (탭 제목)
    Wt(String),
    /// 그 밖의 앱 창 (VS Code, 기본 콘솔 창 등)
    Window(HWND),
    None,
}

fn find_host(procs: &std::collections::HashMap<u32, win::Proc>, claude: u32, folder: &str) -> (Host, String) {
    let (tab_title, visible_console) = win::console_title(claude);
    let anc = win::ancestors(procs, claude);
    let anc = anc.get(1..).unwrap_or(&[]);
    if anc.iter().any(|p| p.name.eq_ignore_ascii_case("WindowsTerminal.exe")) {
        return (Host::Wt(tab_title.clone()), tab_title);
    }
    if let Some(h) = visible_console {
        return (Host::Window(h), tab_title);
    }
    // VS Code 같은 앱: 조상 프로세스 중 창을 가진 첫 프로세스의 창. 작업 폴더 이름이 제목에 든 창을 먼저 고른다.
    let folder_lower = folder.to_lowercase();
    for p in anc {
        let wins = win::windows_of(p.pid);
        if let Some(&first) = wins.first() {
            let pick = wins
                .iter()
                .copied()
                .find(|&w| !folder.is_empty() && win::title(w).to_lowercase().contains(&folder_lower))
                .unwrap_or(first);
            return (Host::Window(pick), tab_title);
        }
    }
    (Host::None, tab_title)
}

/// 사용자가 지금 그 탭/창을 보고 있는지. 두 번째 값은 로그용 설명.
fn in_view(host: &Host) -> (bool, String) {
    let fg = win::foreground();
    match host {
        Host::Window(h) => (fg == *h, String::new()),
        Host::None => (false, String::new()),
        Host::Wt(tab_title) => {
            if tab_title.is_empty() || win::class_name(fg) != win::WT_CLASS {
                return (false, String::new());
            }
            let Some(uia) = win::Uia::new() else { return (false, "error: UIA unavailable".into()) };
            let selected: Vec<String> =
                uia.tabs_of(fg).into_iter().filter(|t| t.is_selected()).map(|t| t.name).collect();
            let detail = format!("selected=[{}]", selected.join(" | "));
            (selected.len() == 1 && win::same_tab(&selected[0], tab_title), detail)
        }
    }
}

fn notify(args: &[String]) -> i32 {
    let event = args.first().map(String::as_str).unwrap_or("Stop");
    let seconds = args
        .iter()
        .position(|a| a == "--seconds")
        .and_then(|i| args.get(i + 1))
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(15.0);

    let mut raw = String::new();
    let _ = std::io::stdin().read_to_string(&mut raw);
    let data: serde_json::Value = serde_json::from_str(&raw).unwrap_or_default();
    let folder = data["cwd"]
        .as_str()
        .map(|c| c.trim_end_matches(['\\', '/']).rsplit(['\\', '/']).next().unwrap_or("").to_string())
        .unwrap_or_default();

    let (title, mut body) = match event {
        "Notification" => (
            "Claude Code - 확인 필요",
            data["message"].as_str().unwrap_or("입력을 기다리고 있습니다.").to_string(),
        ),
        "Question" => (
            "Claude Code - 질문",
            data["tool_input"]["questions"][0]["question"].as_str().unwrap_or("답변을 기다리고 있습니다.").to_string(),
        ),
        _ => ("Claude Code - 작업 완료", "응답이 끝났습니다.".to_string()),
    };
    if !folder.is_empty() {
        body = format!("[{folder}] {body}");
    }

    // Claude Code가 떠 있는 곳(Windows Terminal 탭, VS Code 창 등)을 찾는다.
    let procs = win::processes();
    let claude = win::claude_pid(&procs);
    let (host, tab_title) = if claude != 0 { find_host(&procs, claude, &folder) } else { (Host::None, String::new()) };

    // 사용자가 지금 그 탭/창을 보고 있으면 토스트를 띄우지 않는다. 진동은 별도 훅이라 그대로 온다.
    let (seen, detail) = in_view(&host);
    let parents: Vec<&str> =
        win::ancestors(&procs, std::process::id()).iter().skip(1).take(3).map(|p| p.name.as_str()).collect();
    let kind = match host {
        Host::Wt(_) => "wt",
        Host::Window(_) => "window",
        Host::None => "none",
    };
    append_log(
        "claude-notify.log",
        &format!(
            "{} event={event} pid={claude} hook={} parent={} kind={kind} tab=[{tab_title}] fg=[{}] {detail} inView={seen}",
            now(),
            std::process::id(),
            parents.join("<"),
            win::title(win::foreground()),
        ),
    );
    if seen {
        return 0;
    }

    let hwnd = match host {
        Host::Window(h) => h.0 as isize,
        _ => 0,
    };
    let launch = format!("claude-focus:{claude}/{hwnd}");
    let xml = format!(
        "<toast duration='long' activationType='protocol' launch='{}'><visual><binding template='ToastGeneric'>\
         <text>{}</text><text>{}</text></binding></visual><audio src='ms-winsoundevent:Notification.Default'/></toast>",
        xml_escape(&launch),
        xml_escape(title),
        xml_escape(&body)
    );
    match show_toast(&xml, Duration::from_secs_f64(seconds.max(0.0))) {
        Ok(()) => 0,
        Err(e) => {
            println!("toast failed: {e}");
            1
        }
    }
}

/// 토스트를 띄우고, 지정한 시간이 지나면 거둔다.
fn show_toast(xml: &str, keep: Duration) -> windows::core::Result<()> {
    let doc = XmlDocument::new()?;
    doc.LoadXml(&HSTRING::from(xml))?;
    let toast = ToastNotification::CreateToastNotification(&doc)?;
    let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_ID))?;
    notifier.Show(&toast)?;
    std::thread::sleep(keep);
    notifier.Hide(&toast)
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('\'', "&apos;").replace('"', "&quot;")
}

// ---------------------------------------------------------------- focus

/// 토스트를 눌렀을 때: Claude Code가 떠 있는 Windows Terminal 탭이나 앱 창을 앞으로 가져온다.
/// 창 핸들이 0이면 Windows Terminal 탭을 찾는다.
fn focus(uri: &str) -> i32 {
    let rest = uri.trim_start_matches("claude-focus:").trim_matches('/');
    let mut parts = rest.split('/');
    let digits = |s: Option<&str>| s.unwrap_or("").chars().filter(char::is_ascii_digit).collect::<String>();
    let claude: u32 = digits(parts.next()).parse().unwrap_or(0);
    let hwnd: isize = digits(parts.next()).parse().unwrap_or(0);
    let h = HWND(hwnd as *mut _);

    let result = if hwnd != 0 && win::is_window(h) {
        format!("window=[{}] raised={}", win::title(h), win::raise(h))
    } else if claude != 0 {
        let (tab_title, _) = win::console_title(claude);
        match win::Uia::new() {
            Some(uia) => {
                let hit = uia.find_tab(&tab_title);
                let (raised, selected) = match &hit {
                    Some(t) => (win::raise(t.window), t.select()),
                    None => (false, false),
                };
                let names: Vec<String> = uia.all_tabs().into_iter().map(|t| t.name).collect();
                format!(
                    "title=[{tab_title}] tabFound={} raised={raised} selected={selected} tabs=[{}]",
                    hit.is_some(),
                    names.join(" | ")
                )
            }
            None => format!("title=[{tab_title}] error: UIA unavailable"),
        }
    } else {
        String::new()
    };
    let line = format!("{} uri={uri} {result}", now());
    let _ = std::fs::write(temp_path("claude-focus.log"), format!("{line}\n"));
    println!("{line}");
    0
}

// ---------------------------------------------------------------- register

/// claude-focus: 주소를 현재 사용자(HKCU)에 등록한다. 실행 파일 경로가 바뀌었을 때만 다시 쓴다.
/// 수동 제거: reg delete HKCU\Software\Classes\claude-focus /f
fn register() -> i32 {
    let Ok(exe) = std::env::current_exe() else { return 1 };
    let cmd = format!("\"{}\" focus \"%1\"", exe.display());
    let command_key = format!(r"{PROTOCOL_KEY}\shell\open\command");
    if reg_get(&command_key).as_deref() == Some(cmd.as_str()) {
        return 0;
    }
    let ok = reg_set(PROTOCOL_KEY, None, "URL:Claude Code Focus")
        && reg_set(PROTOCOL_KEY, Some("URL Protocol"), "")
        && reg_set(&command_key, None, &cmd);
    println!("registered: {cmd}");
    if ok { 0 } else { 1 }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn reg_get(key: &str) -> Option<String> {
    let key_w = wide(key);
    let mut buf = [0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key_w.as_ptr()),
            PCWSTR::null(),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if r.is_err() {
        return None;
    }
    let n = (size as usize / 2).saturating_sub(1);
    Some(String::from_utf16_lossy(&buf[..n]))
}

fn reg_set(key: &str, name: Option<&str>, value: &str) -> bool {
    let key_w = wide(key);
    let name_w = name.map(wide);
    let value_w = wide(value);
    unsafe {
        let mut hkey = HKEY::default();
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(key_w.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        )
        .is_err()
        {
            return false;
        }
        let bytes = std::slice::from_raw_parts(value_w.as_ptr().cast::<u8>(), value_w.len() * 2);
        let name_p = name_w.as_ref().map_or(PCWSTR::null(), |n| PCWSTR(n.as_ptr()));
        let ok = RegSetValueExW(hkey, name_p, None, REG_SZ, Some(bytes)).is_ok();
        let _ = RegCloseKey(hkey);
        ok
    }
}

// ---------------------------------------------------------------- util

fn temp_path(name: &str) -> PathBuf {
    std::env::temp_dir().join(name)
}

/// 로그 파일 끝에 한 줄 붙이고 최근 30줄만 남긴다.
fn append_log(name: &str, line: &str) {
    let path = temp_path(name);
    let old = std::fs::read(&path).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let mut lines: Vec<&str> = old.trim_start_matches('\u{feff}').lines().collect();
    lines.push(line);
    let keep = &lines[lines.len().saturating_sub(30)..];
    let _ = std::fs::write(&path, keep.join("\n") + "\n");
}

fn now() -> String {
    let t = unsafe { GetLocalTime() };
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}
