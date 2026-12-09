// Claude Code가 떠 있는 창(또는 Windows Terminal 탭)을 찾고, 보고 있는지 확인하고, 앞으로 가져온다.
use std::collections::HashMap;

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::System::Console::{AttachConsole, FreeConsole, GetConsoleTitleW, GetConsoleWindow};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationSelectionItemPattern, TreeScope_Descendants,
    UIA_ControlTypePropertyId, UIA_SelectionItemPatternId, UIA_TabItemControlTypeId,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, VK_MENU, keybd_event};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GetClassNameW, GetForegroundWindow, GetWindow, GetWindowTextW, GetWindowThreadProcessId,
    IsIconic, IsWindow, IsWindowVisible, SW_RESTORE, SetForegroundWindow, ShowWindow,
};
use windows::core::BOOL;

pub const WT_CLASS: &str = "CASCADIA_HOSTING_WINDOW_CLASS";

pub struct Proc {
    pub pid: u32,
    pub ppid: u32,
    pub name: String,
}

/// 프로세스 목록 (pid -> 부모 pid, exe 이름)
pub fn processes() -> HashMap<u32, Proc> {
    let mut map = HashMap::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return map };
        let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        if Process32FirstW(snap, &mut e).is_ok() {
            loop {
                let name = wide_to_string(&e.szExeFile);
                map.insert(e.th32ProcessID, Proc { pid: e.th32ProcessID, ppid: e.th32ParentProcessID, name });
                if Process32NextW(snap, &mut e).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    map
}

/// start 자신부터 위로 올라가는 조상 목록 (최대 12단계)
pub fn ancestors(procs: &HashMap<u32, Proc>, start: u32) -> Vec<&Proc> {
    let mut list: Vec<&Proc> = Vec::new();
    let mut cur = procs.get(&start);
    while let Some(p) = cur {
        if list.len() >= 12 || list.iter().any(|q| q.pid == p.pid) {
            break;
        }
        list.push(p);
        cur = procs.get(&p.ppid);
    }
    list
}

pub fn claude_pid(procs: &HashMap<u32, Proc>) -> u32 {
    ancestors(procs, std::process::id())
        .iter()
        .find(|p| p.name.eq_ignore_ascii_case("claude.exe"))
        .map_or(0, |p| p.pid)
}

/// 그 프로세스의 콘솔 제목과, 실제로 보이는 콘솔 창(기본 콘솔 호스트일 때만; ConPTY는 숨은 창이라 None)
pub fn console_title(pid: u32) -> (String, Option<HWND>) {
    unsafe {
        let _ = FreeConsole();
        if AttachConsole(pid).is_err() {
            return (String::new(), None);
        }
        let mut buf = [0u16; 1024];
        let n = GetConsoleTitleW(&mut buf) as usize;
        let title = String::from_utf16_lossy(&buf[..n.min(buf.len())]);
        let cw = GetConsoleWindow();
        let visible = (!cw.is_invalid() && IsWindowVisible(cw).as_bool()).then_some(cw);
        let _ = FreeConsole();
        (title, visible)
    }
}

pub fn title(h: HWND) -> String {
    let mut buf = [0u16; 512];
    let n = unsafe { GetWindowTextW(h, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n])
}

pub fn class_name(h: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetClassNameW(h, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n])
}

pub fn foreground() -> HWND {
    unsafe { GetForegroundWindow() }
}

pub fn is_window(h: HWND) -> bool {
    unsafe { IsWindow(Some(h)).as_bool() }
}

/// 보이는 최상위 창을 앞에 있는 순서(Z 순서)로 모두
fn top_windows() -> Vec<HWND> {
    unsafe extern "system" fn cb(h: HWND, l: LPARAM) -> BOOL {
        let list = unsafe { &mut *(l.0 as *mut Vec<HWND>) };
        list.push(h);
        BOOL(1)
    }
    let mut list: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut list as *mut _ as isize));
    }
    list.retain(|&h| unsafe { IsWindowVisible(h).as_bool() });
    list
}

/// 그 프로세스가 가진, 제목 있는 최상위 창 (Z 순서)
pub fn windows_of(pid: u32) -> Vec<HWND> {
    top_windows()
        .into_iter()
        .filter(|&h| {
            let mut owner_pid = 0u32;
            unsafe { GetWindowThreadProcessId(h, Some(&mut owner_pid)) };
            owner_pid == pid
                && unsafe { GetWindow(h, GW_OWNER) }.map_or(true, |o| o.is_invalid())
                && !title(h).is_empty()
        })
        .collect()
}

pub fn raise(h: HWND) -> bool {
    unsafe {
        if IsIconic(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        }
        // 다른 앱이 앞에 있을 때 SetForegroundWindow가 막히지 않도록 Alt 키를 한 번 눌렀다 뗀다.
        keybd_event(VK_MENU.0 as u8, 0, KEYBD_EVENT_FLAGS(0), 0);
        keybd_event(VK_MENU.0 as u8, 0, KEYEVENTF_KEYUP, 0);
        SetForegroundWindow(h).as_bool()
    }
}

/// 맨 앞 글자 묶음(✳, ◑ 같은 진행 표시)을 떼고 비교한다.
pub fn same_tab(a: &str, b: &str) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    fn strip(s: &str) -> &str {
        let s = s.trim_start();
        match s.find(char::is_whitespace) {
            Some(i) => s[i..].trim(),
            None => s.trim(),
        }
    }
    a == b || strip(a) == strip(b)
}

pub struct WtTab {
    pub window: HWND,
    pub element: IUIAutomationElement,
    pub name: String,
}

impl WtTab {
    pub fn is_selected(&self) -> bool {
        self.selection().is_some_and(|p| unsafe { p.CurrentIsSelected() }.is_ok_and(|b| b.as_bool()))
    }
    pub fn select(&self) -> bool {
        self.selection().is_some_and(|p| unsafe { p.Select() }.is_ok())
    }
    fn selection(&self) -> Option<IUIAutomationSelectionItemPattern> {
        unsafe { self.element.GetCurrentPatternAs(UIA_SelectionItemPatternId) }.ok()
    }
}

pub struct Uia(IUIAutomation);

impl Uia {
    pub fn new() -> Option<Self> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok().map(Uia)
        }
    }

    /// Windows Terminal 창 하나의 탭들
    pub fn tabs_of(&self, window: HWND) -> Vec<WtTab> {
        let mut out = Vec::new();
        unsafe {
            let Ok(root) = self.0.ElementFromHandle(window) else { return out };
            let Ok(cond) = self.0.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_TabItemControlTypeId.0))
            else {
                return out;
            };
            let Ok(found) = root.FindAll(TreeScope_Descendants, &cond) else { return out };
            for i in 0..found.Length().unwrap_or(0) {
                if let Ok(element) = found.GetElement(i) {
                    let name = element.CurrentName().map(|b| b.display().to_string()).unwrap_or_default();
                    out.push(WtTab { window, element, name });
                }
            }
        }
        out
    }

    /// 모든 Windows Terminal 창의 탭들
    pub fn all_tabs(&self) -> Vec<WtTab> {
        top_windows().into_iter().filter(|&h| class_name(h) == WT_CLASS).flat_map(|h| self.tabs_of(h)).collect()
    }

    pub fn find_tab(&self, tab_title: &str) -> Option<WtTab> {
        let tabs = self.all_tabs();
        let exact = tabs.iter().position(|t| t.name == tab_title);
        let idx = exact.or_else(|| tabs.iter().position(|t| same_tab(&t.name, tab_title)))?;
        tabs.into_iter().nth(idx)
    }
}

fn wide_to_string(w: &[u16]) -> String {
    let n = w.iter().position(|&c| c == 0).unwrap_or(w.len());
    String::from_utf16_lossy(&w[..n])
}
