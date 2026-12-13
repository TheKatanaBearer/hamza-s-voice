//! Late-bound COM automation, the way scripts use it: Office, the Windows shell, WMI and Task Scheduler.
use anyhow::{Context, Result, bail};
use windows::Win32::Globalization::LOCALE_USER_DEFAULT;
use windows::Win32::System::Com::*;
use windows::Win32::System::Ole::DISPID_PROPERTYPUT;
use windows::Win32::System::Variant::*;
use windows::core::{BSTR, GUID, HSTRING, Interface, PCWSTR};

pub fn init() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
}

#[derive(Clone)]
pub struct Disp(pub IDispatch);

/// A value passed to or returned from a script object.
pub type Var = VARIANT;
pub fn s(v: &str) -> Var {
    VARIANT::from(BSTR::from(v))
}
pub fn i(v: i32) -> Var {
    VARIANT::from(v)
}
pub fn b(v: bool) -> Var {
    VARIANT::from(v)
}
pub fn empty() -> Var {
    VARIANT::default()
}

impl Disp {
    pub fn create(prog_id: &str) -> Result<Disp> {
        init();
        unsafe {
            let id = CLSIDFromProgID(&HSTRING::from(prog_id)).with_context(|| format!("{prog_id} is not installed"))?;
            Ok(Disp(CoCreateInstance(&id, None, CLSCTX_INPROC_SERVER | CLSCTX_LOCAL_SERVER).with_context(|| format!("{prog_id} would not start"))?))
        }
    }

    fn invoke(&self, name: &str, flags: DISPATCH_FLAGS, args: &[Var]) -> Result<Var> {
        unsafe {
            let wide = HSTRING::from(name);
            let mut id = 0;
            self.0
                .GetIDsOfNames(&GUID::zeroed(), &PCWSTR(wide.as_ptr()), 1, LOCALE_USER_DEFAULT, &mut id)
                .with_context(|| format!("no '{name}' here"))?;
            let mut reversed: Vec<Var> = args.iter().rev().cloned().collect();
            let mut put = DISPID_PROPERTYPUT;
            let mut p = DISPPARAMS { rgvarg: reversed.as_mut_ptr(), cArgs: reversed.len() as u32, ..Default::default() };
            if flags == DISPATCH_PROPERTYPUT {
                p.rgdispidNamedArgs = &mut put;
                p.cNamedArgs = 1;
            }
            let (mut out, mut problem) = (VARIANT::default(), EXCEPINFO::default());
            if let Err(e) =
                self.0.Invoke(id, &GUID::zeroed(), LOCALE_USER_DEFAULT, flags, &p, Some(&mut out), Some(&mut problem), None)
            {
                let why = problem.bstrDescription.to_string();
                bail!("{}", if why.is_empty() { format!("{name}: {}", e.message()) } else { why });
            }
            Ok(out)
        }
    }
    pub fn call(&self, name: &str, args: &[Var]) -> Result<Var> {
        self.invoke(name, DISPATCH_METHOD | DISPATCH_PROPERTYGET, args)
    }
    pub fn get(&self, name: &str) -> Result<Var> {
        self.invoke(name, DISPATCH_PROPERTYGET, &[])
    }
    pub fn put(&self, name: &str, value: Var) -> Result<()> {
        self.invoke(name, DISPATCH_PROPERTYPUT, &[value]).map(drop)
    }
    /// A call or property whose result is another object.
    pub fn obj(&self, name: &str, args: &[Var]) -> Result<Disp> {
        to_obj(&self.call(name, args)?).with_context(|| format!("{name} gave nothing"))
    }
    pub fn text(&self, name: &str) -> String {
        self.get(name).map(|v| to_text(&v)).unwrap_or_default()
    }
    pub fn num(&self, name: &str) -> Option<f64> {
        self.get(name).ok().and_then(|v| to_num(&v))
    }
}

pub fn to_obj(v: &Var) -> Option<Disp> {
    unsafe {
        let raw = &v.Anonymous.Anonymous;
        match raw.vt {
            VT_DISPATCH => (*raw.Anonymous.pdispVal).clone().map(Disp),
            VT_UNKNOWN => (*raw.Anonymous.punkVal).as_ref().and_then(|u| u.cast().ok()).map(Disp),
            _ => None,
        }
    }
}
pub fn to_text(v: &Var) -> String {
    unsafe {
        let vt = v.Anonymous.Anonymous.vt;
        if vt == VT_EMPTY || vt == VT_NULL {
            return String::new();
        }
        let mut out = VARIANT::default();
        match VariantChangeType(&mut out, v, VAR_CHANGE_FLAGS(0), VT_BSTR) {
            Ok(()) => (*out.Anonymous.Anonymous.Anonymous.bstrVal).to_string(),
            Err(_) => String::new(),
        }
    }
}
pub fn to_num(v: &Var) -> Option<f64> {
    unsafe {
        if v.Anonymous.Anonymous.vt == VT_BOOL {
            return Some(v.Anonymous.Anonymous.Anonymous.boolVal.as_bool() as i32 as f64);
        }
    }
    to_text(v).replace(',', ".").parse().ok()
}

/// The rows of a WMI query.
pub fn wmi(namespace: &str, query: &str) -> Result<Vec<Disp>> {
    let server = Disp::create("WbemScripting.SWbemLocator")?.obj("ConnectServer", &[s("."), s(namespace)])?;
    let rows = server.obj("ExecQuery", &[s(query)])?;
    let n = rows.num("Count").with_context(|| format!("Windows did not answer: {query}"))? as i32;
    (0..n).map(|k| rows.obj("ItemIndex", &[i(k)])).collect()
}
