//! Opens a notification-area icon's own menu, as a right-click on it in the taskbar would.
//!
//! Only the taskbar knows how to reach an icon's application (the window and message it gave
//! Windows), so Moorlet asks the taskbar through UI Automation: it finds the icon by the start of
//! its name (its tooltip) among the taskbar's icons, or else opens the taskbar's "show hidden
//! icons" overflow and finds it there, then asks for its context menu. Everything runs on a thread
//! of its own: the taskbar can take a moment to answer.

use std::time::Duration;

use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::*;
use windows::core::*;

/// Opens the menu of the notification-area icon whose name starts with `name`.
pub fn show_menu(name: String) {
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        if let Err(e) = open(&name) {
            eprintln!("tray menu: {e}");
        }
    });
}

unsafe fn open(name: &str) -> Result<()> {
    unsafe {
        let automation: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
        let root = automation.GetRootElement()?;
        let by_class = |class: &str| automation.CreatePropertyCondition(UIA_ClassNamePropertyId, &VARIANT::from(class));
        let taskbar = root.FindFirst(TreeScope_Children, &by_class("Shell_TrayWnd")?)?;

        // An icon kept on the taskbar itself.
        if let Some(icon) = find_icon(&automation, &taskbar, name) {
            return context_menu(&icon);
        }

        // Else in the overflow: open it with its button, then wait for it to appear.
        let chevron = taskbar.FindFirst(TreeScope_Descendants, &by_class("SystemTray.NormalButton")?)?;
        let invoke: IUIAutomationInvokePattern = chevron.GetCurrentPatternAs(UIA_InvokePatternId)?;
        invoke.Invoke()?;
        let mut opened = false;
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(100));
            if let Ok(overflow) = root.FindFirst(TreeScope_Children, &by_class("TopLevelWindowForOverflowXamlIsland")?) {
                opened = true;
                if let Some(icon) = find_icon(&automation, &overflow, name) {
                    return context_menu(&icon);
                }
            }
        }
        // Not there (Windows remembers icons an application no longer shows): close the overflow
        // this opened.
        if opened {
            let _ = invoke.Invoke();
        }
        Err(Error::new(windows::Win32::Foundation::E_FAIL, format!("no notification-area icon named {name}")))
    }
}

/// The element under `scope` whose name starts with `name` (an icon's name is its tooltip).
unsafe fn find_icon(automation: &IUIAutomation, scope: &IUIAutomationElement, name: &str) -> Option<IUIAutomationElement> {
    unsafe {
        let all = scope.FindAll(TreeScope_Descendants, &automation.CreateTrueCondition().ok()?).ok()?;
        // Names can start with a space (" Claude").
        let wanted = name.trim().to_lowercase();
        (0..all.Length().ok()?).filter_map(|i| all.GetElement(i).ok()).find(|e| {
            let control = e.CurrentControlType().unwrap_or_default();
            control == UIA_ButtonControlTypeId && e.CurrentName().map(|n| n.to_string().trim().to_lowercase().starts_with(&wanted)).unwrap_or(false)
        })
    }
}

/// The icon's context menu; an icon that offers none gets its click instead.
unsafe fn context_menu(icon: &IUIAutomationElement) -> Result<()> {
    unsafe {
        match icon.cast::<IUIAutomationElement3>().and_then(|e| e.ShowContextMenu()) {
            Ok(()) => Ok(()),
            Err(_) => icon.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)?.Invoke(),
        }
    }
}
