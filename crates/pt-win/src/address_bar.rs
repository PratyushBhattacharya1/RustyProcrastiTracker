//! The address bar of Chrome and Edge, read through UI Automation, as the C++
//! `update_url` (`src/ddeutil.h`) does it: find the edit control of class
//! `OmniboxViewViews` in the window and take its value.
//!
//! The C++ app also asks Firefox, Internet Explorer, Opera and Netscape for their URL
//! over DDE. Every one of them has dropped DDE or is gone, and a DDE request can stall
//! for seconds, so this port leaves it out.

use std::mem::ManuallyDrop;

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Variant::{VARIANT, VT_BSTR, VT_I4, VariantClear};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomation2, IUIAutomationCacheRequest,
    IUIAutomationCondition, IUIAutomationValuePattern, TreeScope_Descendants,
    UIA_ClassNamePropertyId, UIA_ControlTypePropertyId, UIA_EditControlTypeId, UIA_ValuePatternId,
    UIA_ValueValuePropertyId,
};
use windows::Win32::UI::WindowsAndMessaging::GetClassNameW;
use windows::core::{BSTR, Interface, Result};

use crate::util::from_wide;

/// The window class of Chromium browser windows, Chrome's and Edge's included.
const BROWSER_CLASS: &str = "Chrome_WidgetWin_1";

/// How long a UI Automation call may wait for a browser, in milliseconds. The defaults
/// are much longer, and a browser that hangs would hold up sampling until they pass.
const TIMEOUT_MS: u32 = 2000;

/// What it takes to find the address bar, made once.
pub struct AddressBar {
    automation: IUIAutomation,
    condition: IUIAutomationCondition,
    cache: IUIAutomationCacheRequest,
}

impl AddressBar {
    /// Needs COM initialized on the calling thread, which must be the only one using it.
    pub fn new() -> Result<AddressBar> {
        // SAFETY: COM is initialized on this thread (the caller's duty); the VARIANTs are
        // built with matching type tags and cleared after use.
        unsafe {
            let automation: IUIAutomation =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
            if let Ok(automation) = automation.cast::<IUIAutomation2>() {
                let _ = automation.SetConnectionTimeout(TIMEOUT_MS);
                let _ = automation.SetTransactionTimeout(TIMEOUT_MS);
            }
            let mut edit = VARIANT::default();
            {
                let v = &mut *edit.Anonymous.Anonymous;
                v.vt = VT_I4;
                v.Anonymous.lVal = UIA_EditControlTypeId.0;
            }
            let mut class = VARIANT::default();
            {
                let v = &mut *class.Anonymous.Anonymous;
                v.vt = VT_BSTR;
                v.Anonymous.bstrVal = ManuallyDrop::new(BSTR::from("OmniboxViewViews"));
            }
            let is_edit = automation.CreatePropertyCondition(UIA_ControlTypePropertyId, &edit);
            let is_omnibox = automation.CreatePropertyCondition(UIA_ClassNamePropertyId, &class);
            let _ = VariantClear(&mut edit);
            let _ = VariantClear(&mut class);
            let condition = automation.CreateAndCondition(&is_edit?, &is_omnibox?)?;
            let cache = automation.CreateCacheRequest()?;
            cache.AddPattern(UIA_ValuePatternId)?;
            cache.AddProperty(UIA_ValueValuePropertyId)?;
            Ok(AddressBar {
                automation,
                condition,
                cache,
            })
        }
    }

    /// The text in the address bar of `window`, or nothing if it isn't a Chromium
    /// browser window or has no address bar (an app window, a popup).
    pub fn read(&self, window: HWND) -> String {
        let mut class = [0u16; 256];
        // SAFETY: class is a valid buffer of the length passed.
        let len = unsafe { GetClassNameW(window, &mut class) };
        if len <= 0 || from_wide(&class) != BROWSER_CLASS {
            return String::new();
        }
        self.value(window).unwrap_or_default()
    }

    fn value(&self, window: HWND) -> Result<String> {
        // SAFETY: plain UI Automation calls on interfaces this thread created.
        unsafe {
            let root = self.automation.ElementFromHandle(window)?;
            let bar =
                root.FindFirstBuildCache(TreeScope_Descendants, &self.condition, &self.cache)?;
            let value: IUIAutomationValuePattern = bar.GetCachedPatternAs(UIA_ValuePatternId)?;
            Ok(String::from_utf16_lossy(&value.CachedValue()?))
        }
    }
}
