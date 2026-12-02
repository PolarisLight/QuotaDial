use core_foundation::{
    array::CFArray,
    base::{CFType, CFTypeRef, TCFType},
    boolean::CFBoolean,
    dictionary::{CFDictionary, CFDictionaryRef},
    string::{CFString, CFStringRef},
};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    static kAXTrustedCheckOptionPrompt: CFStringRef;
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> bool;
    fn AXUIElementCreateApplication(pid: i32) -> CFTypeRef;
    fn AXUIElementCopyAttributeValue(
        element: CFTypeRef,
        attribute: CFStringRef,
        result: *mut CFTypeRef,
    ) -> i32;
    fn AXUIElementSetMessagingTimeout(element: CFTypeRef, timeout: f32) -> i32;
}
extern "C" {
    fn proc_pidpath(pid: i32, buffer: *mut u8, size: u32) -> i32;
}

pub fn bundle(home: &Path) -> Option<PathBuf> {
    [
        PathBuf::from("/Applications/Antigravity.app"),
        home.join("Applications/Antigravity.app"),
    ]
    .into_iter()
    .find(|path| path.join("Contents/MacOS/Antigravity").is_file())
}

pub fn trusted(prompt: bool) -> bool {
    unsafe {
        if !prompt {
            return AXIsProcessTrusted();
        }
        let option = CFString::wrap_under_get_rule(kAXTrustedCheckOptionPrompt);
        let options = CFDictionary::from_CFType_pairs(&[(option, CFBoolean::true_value())]);
        AXIsProcessTrustedWithOptions(options.as_concrete_TypeRef())
    }
}

fn app_pid(bundle: &Path) -> Option<i32> {
    let expected = bundle
        .join("Contents/MacOS/Antigravity")
        .canonicalize()
        .ok()?;
    let output = Command::new("/usr/bin/pgrep")
        .args(["-x", "Antigravity"])
        .output()
        .ok()?;
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.trim().parse::<i32>().ok())
        .find(|&pid| {
            let mut path = [0_u8; 4096];
            let count = unsafe { proc_pidpath(pid, path.as_mut_ptr(), path.len() as u32) };
            if count <= 0 {
                return false;
            }
            let Ok(path) = std::str::from_utf8(&path[..count as usize]) else {
                return false;
            };
            Path::new(path.trim_end_matches('\0')) == expected
        })
}

fn attribute(element: &CFType, name: &str) -> Option<CFType> {
    let name = CFString::new(name);
    let mut result = std::ptr::null();
    unsafe {
        if AXUIElementCopyAttributeValue(
            element.as_CFTypeRef(),
            name.as_concrete_TypeRef(),
            &mut result,
        ) != 0
            || result.is_null()
        {
            return None;
        }
        Some(CFType::wrap_under_create_rule(result))
    }
}

fn text(element: &CFType, name: &str) -> Option<String> {
    attribute(element, name)?
        .downcast_into::<CFString>()
        .map(|text| text.to_string())
}

fn children(element: &CFType, name: &str) -> Vec<CFType> {
    attribute(element, name)
        .and_then(|value| value.downcast_into::<CFArray>())
        .map_or_else(Vec::new, |items| {
            items
                .iter()
                .take(120)
                .filter_map(|item| {
                    let item = *item;
                    if item.is_null() {
                        return None;
                    }
                    // AXChildren/AXWindows retain their elements for the array lifetime.
                    Some(unsafe { CFType::wrap_under_get_rule(item) })
                })
                .collect()
        })
}

pub fn read(home: &Path) -> Result<Value, &'static str> {
    let bundle = bundle(home).ok_or("未检测到 Antigravity 桌面版")?;
    if !trusted(false) {
        return Err("待授权辅助功能");
    }
    let pid = app_pid(&bundle).ok_or("请打开 Antigravity 桌面版")?;
    let root = unsafe {
        let element = AXUIElementCreateApplication(pid);
        if element.is_null() {
            return Err("暂时无法读取 Antigravity 窗口");
        }
        AXUIElementSetMessagingTimeout(element, 0.25);
        CFType::wrap_under_create_rule(element)
    };
    let mut stack: Vec<_> = children(&root, "AXWindows")
        .into_iter()
        .rev()
        .map(|element| (element, false))
        .collect();
    let mut rows = Vec::new();
    let mut quota_section = false;
    let deadline = Instant::now() + Duration::from_secs(2);
    for _ in 0..800 {
        if Instant::now() >= deadline {
            break;
        }
        let Some((element, settings)) = stack.pop() else {
            break;
        };
        let role = text(&element, "AXRole").unwrap_or_default();
        let mut settings = settings;
        if role == "AXGroup" || role == "AXWindow" {
            settings |= ["AXDescription", "AXTitle"]
                .iter()
                .any(|attribute| text(&element, attribute).as_deref() == Some("Settings"));
        }
        if settings
            && (role == "AXHeading"
                || role == "AXStaticText"
                || (quota_section && role == "AXGroup"))
        {
            for name in ["AXTitle", "AXValue", "AXDescription"] {
                let Some(value) = text(&element, name) else {
                    continue;
                };
                let value = value.trim();
                if value.starts_with("Models & Usage") || value == "Model Quota" {
                    quota_section = true;
                }
                if quota_section
                    && (matches!(value, "Gemini Models" | "Claude and GPT models")
                        || value.starts_with("Weekly Limit Remaining")
                        || value.starts_with("Five Hour Limit Remaining"))
                {
                    rows.push(value.to_owned());
                    break;
                }
            }
        }
        stack.extend(
            children(&element, "AXChildren")
                .into_iter()
                .rev()
                .map(|child| (child, settings)),
        );
    }
    super::antigravity_live::parse_desktop_rows(
        &rows.iter().map(String::as_str).collect::<Vec<_>>(),
        chrono::Utc::now().timestamp_millis(),
    )
    .ok_or("请在 Antigravity 打开 Settings → Models")
}
