//! The built-in screen's brightness, read and set through WMI (WmiMonitorBrightness), as Windows'
//! own slider does. External screens are not reached this way: on a PC without a built-in
//! screen, `level` gives None.

use std::cell::RefCell;

use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, CoSetProxyBlanket, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Variant::{VARIANT, VT_I4, VariantClear, VariantToStringAlloc, VariantToUInt32};
use windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemLocator, IWbemServices, WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_FLAG_RETURN_WBEM_COMPLETE,
    WBEM_INFINITE, WbemLocator,
};
use windows::core::*;

thread_local! {
    /// The connection to WMI's root\wmi namespace, made once: making it takes tens of milliseconds.
    static SERVICES: RefCell<Option<IWbemServices>> = const { RefCell::new(None) };
}

fn services() -> Result<IWbemServices> {
    SERVICES.with(|s| {
        if let Some(services) = s.borrow().as_ref() {
            return Ok(services.clone());
        }
        let services = unsafe {
            let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
            let services = locator.ConnectServer(&BSTR::from("ROOT\\WMI"), &BSTR::new(), &BSTR::new(), &BSTR::new(), 0, &BSTR::new(), None)?;
            // Impersonation: WMI's providers refuse a caller that only identifies itself.
            // 10: RPC_C_AUTHN_WINNT; 0: RPC_C_AUTHZ_NONE.
            CoSetProxyBlanket(&services, 10, 0, PCWSTR::null(), RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE, None, EOAC_NONE)?;
            services
        };
        *s.borrow_mut() = Some(services.clone());
        Ok(services)
    })
}

/// The first object a query finds.
fn first(services: &IWbemServices, query: &str) -> Result<IWbemClassObject> {
    unsafe {
        let found = services.ExecQuery(&BSTR::from("WQL"), &BSTR::from(query), WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY, None)?;
        let mut objects = [None];
        let mut returned = 0;
        found.Next(WBEM_INFINITE, &mut objects, &mut returned).ok()?;
        objects[0].take().ok_or_else(|| Error::from(windows::Win32::Foundation::E_FAIL))
    }
}

/// The built-in screen's brightness, from 0 to 1; None without one.
pub fn level() -> Option<f32> {
    let services = services().ok()?;
    let monitor = first(&services, "SELECT CurrentBrightness FROM WmiMonitorBrightness WHERE Active=TRUE").ok()?;
    unsafe {
        let mut value = VARIANT::default();
        monitor.Get(w!("CurrentBrightness"), 0, &mut value, None, None).ok()?;
        let level = VariantToUInt32(&value).ok();
        let _ = VariantClear(&mut value);
        level.map(|l| l.min(100) as f32 / 100.0)
    }
}

/// Sets the built-in screen's brightness, from 0 to 1.
pub fn set_level(level: f32) {
    let _ = (|| -> Result<()> {
        let services = services()?;
        let instance = first(&services, "SELECT * FROM WmiMonitorBrightnessMethods WHERE Active=TRUE")?;
        unsafe {
            let mut path = VARIANT::default();
            instance.Get(w!("__PATH"), 0, &mut path, None, None)?;
            let text = VariantToStringAlloc(&path)?;
            let path_text = text.to_string().unwrap_or_default();
            windows::Win32::System::Com::CoTaskMemFree(Some(text.0 as *const _));
            let _ = VariantClear(&mut path);

            let mut class = None;
            services.GetObject(&BSTR::from("WmiMonitorBrightnessMethods"), WBEM_FLAG_RETURN_WBEM_COMPLETE, None, Some(&mut class), None)?;
            let class: IWbemClassObject = class.ok_or_else(|| Error::from(windows::Win32::Foundation::E_FAIL))?;
            let mut signature = None;
            class.GetMethod(w!("WmiSetBrightness"), 0, &mut signature, std::ptr::null_mut())?;
            let input = signature.ok_or_else(|| Error::from(windows::Win32::Foundation::E_FAIL))?.SpawnInstance(0)?;
            input.Put(w!("Timeout"), 0, &int(0), 0)?;
            input.Put(w!("Brightness"), 0, &int((level.clamp(0.0, 1.0) * 100.0).round() as i32), 0)?;
            services.ExecMethod(&BSTR::from(path_text), &BSTR::from("WmiSetBrightness"), WBEM_FLAG_RETURN_WBEM_COMPLETE, None, &input, None, None)?;
        }
        Ok(())
    })();
}

/// A whole number as a VARIANT, which WMI converts to the property's own type.
fn int(n: i32) -> VARIANT {
    let mut v = VARIANT::default();
    unsafe {
        (*v.Anonymous.Anonymous).vt = VT_I4;
        (*v.Anonymous.Anonymous).Anonymous.lVal = n;
    }
    v
}
