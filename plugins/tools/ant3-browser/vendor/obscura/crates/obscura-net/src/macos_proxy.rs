use core_foundation::{
    array::{CFArray, CFArrayRef},
    base::{CFIndex, CFRetain, CFType, TCFType},
    dictionary::{CFDictionary, CFDictionaryRef},
    error::{CFError, CFErrorRef},
    number::CFNumber,
    runloop::{
        kCFRunLoopDefaultMode, CFRunLoopAddSource, CFRunLoopGetCurrent, CFRunLoopRemoveSource,
        CFRunLoopRunInMode, CFRunLoopSourceInvalidate, CFRunLoopSourceRef, CFRunLoopStop,
    },
    string::{CFString, CFStringRef},
    url::{CFURL, CFURLCreateWithString, CFURLRef},
};
use std::{
    ffi::c_void,
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};
use url::Url;

const PAC_TIMEOUT: Duration = Duration::from_secs(3);

#[repr(C)]
struct CFStreamClientContext {
    version: CFIndex,
    info: *mut c_void,
    retain: Option<extern "C" fn(*mut c_void) -> *mut c_void>,
    release: Option<extern "C" fn(*mut c_void)>,
    copy_description: Option<extern "C" fn(*mut c_void) -> CFStringRef>,
}

type CFProxyAutoConfigurationResultCallback =
    extern "C" fn(*mut c_void, CFArrayRef, CFErrorRef);

#[link(name = "CFNetwork", kind = "framework")]
extern "C" {
    fn CFNetworkCopySystemProxySettings() -> CFDictionaryRef;
    fn CFNetworkCopyProxiesForURL(url: CFURLRef, settings: CFDictionaryRef) -> CFArrayRef;
    fn CFNetworkExecuteProxyAutoConfigurationURL(
        pac_url: CFURLRef,
        target_url: CFURLRef,
        cb: CFProxyAutoConfigurationResultCallback,
        client_context: *mut CFStreamClientContext,
    ) -> CFRunLoopSourceRef;
    fn CFNetworkExecuteProxyAutoConfigurationScript(
        pac_script: CFStringRef,
        target_url: CFURLRef,
        cb: CFProxyAutoConfigurationResultCallback,
        client_context: *mut CFStreamClientContext,
    ) -> CFRunLoopSourceRef;

    static kCFProxyTypeKey: CFStringRef;
    static kCFProxyTypeNone: CFStringRef;
    static kCFProxyTypeHTTP: CFStringRef;
    static kCFProxyTypeHTTPS: CFStringRef;
    static kCFProxyTypeSOCKS: CFStringRef;
    static kCFProxyTypeAutoConfigurationURL: CFStringRef;
    static kCFProxyTypeAutoConfigurationJavaScript: CFStringRef;
    static kCFProxyHostNameKey: CFStringRef;
    static kCFProxyPortNumberKey: CFStringRef;
    static kCFProxyAutoConfigurationURLKey: CFStringRef;
    static kCFProxyAutoConfigurationJavaScriptKey: CFStringRef;
}

/// Outcome of resolving macOS system proxy configuration for a URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProxyResolution {
    /// Use an explicit direct connection (either no proxy configured, bypass rule matched,
    /// or PAC returned `DIRECT`).
    Direct,
    /// Route through this proxy URL (`http://...` or `socks5h://...`).
    Proxy(Url),
    /// Proxy auto-configuration (PAC) evaluation failed or timed out and no fallback
    /// proxy entry was available.
    Error(String),
}

enum PacResult {
    Proxies(Vec<PacEntry>),
    Failed(String),
}

#[derive(Debug, Clone)]
enum PacEntry {
    Direct,
    Proxy(Url),
    Unsupported,
}

fn parse_static_entry(entry: &CFDictionary<CFString, CFType>) -> Option<PacEntry> {
    unsafe {
        let kind = entry.find(kCFProxyTypeKey)?.downcast::<CFString>()?;
        if kind == CFString::wrap_under_get_rule(kCFProxyTypeNone) {
            return Some(PacEntry::Direct);
        }
        let scheme = if kind == CFString::wrap_under_get_rule(kCFProxyTypeHTTP)
            || kind == CFString::wrap_under_get_rule(kCFProxyTypeHTTPS)
        {
            "http"
        } else if kind == CFString::wrap_under_get_rule(kCFProxyTypeSOCKS) {
            "socks5h"
        } else {
            return None;
        };
        let host = entry
            .find(kCFProxyHostNameKey)?
            .downcast::<CFString>()?
            .to_string();
        let port = u16::try_from(
            entry
                .find(kCFProxyPortNumberKey)?
                .downcast::<CFNumber>()?
                .to_i32()?,
        )
        .ok()?;
        let mut proxy = Url::parse(&format!("{scheme}://localhost")).ok()?;
        proxy.set_host(Some(&host)).ok()?;
        proxy.set_port(Some(port)).ok()?;
        Some(PacEntry::Proxy(proxy))
    }
}

struct PacCallbackState {
    result: Mutex<Option<PacResult>>,
    done: Condvar,
    run_loop: Mutex<Option<usize>>,
}

extern "C" fn pac_callback(
    client: *mut c_void,
    proxy_list: CFArrayRef,
    error: CFErrorRef,
) {
    if client.is_null() {
        return;
    }
    let state = unsafe { &*(client as *const PacCallbackState) };
    let outcome = if !error.is_null() {
        let cf_err: CFError = unsafe {
            CFRetain(error as *const c_void);
            TCFType::wrap_under_create_rule(error)
        };
        PacResult::Failed(cf_err.description().to_string())
    } else if proxy_list.is_null() {
        PacResult::Failed("PAC returned an empty proxy list".to_string())
    } else {
        let proxies: CFArray<CFDictionary<CFString, CFType>> = unsafe {
            CFRetain(proxy_list as *const c_void);
            TCFType::wrap_under_create_rule(proxy_list)
        };
        let mut entries = Vec::with_capacity(proxies.len() as usize);
        for index in 0..proxies.len() {
            if let Some(item) = proxies.get(index) {
                entries.push(parse_static_entry(&item).unwrap_or(PacEntry::Unsupported));
            }
        }
        PacResult::Proxies(entries)
    };
    if let Ok(mut guard) = state.result.lock() {
        if guard.is_none() {
            *guard = Some(outcome);
        }
    }
    state.done.notify_all();
    if let Ok(rl) = state.run_loop.lock() {
        if let Some(ptr) = *rl {
            unsafe {
                CFRunLoopStop(ptr as _);
            }
        }
    }
}

enum PacInput {
    Url(String),
    Script(String),
}

fn evaluate_pac(input: PacInput, target_url: String, timeout: Duration) -> PacResult {
    let state = Arc::new(PacCallbackState {
        result: Mutex::new(None),
        done: Condvar::new(),
        run_loop: Mutex::new(None),
    });
    let worker_state = state.clone();
    let deadline = Instant::now() + timeout;

    let spawned = std::thread::Builder::new()
        .name("obscura-pac".to_string())
        .spawn(move || unsafe {
            let target_str = CFString::new(&target_url);
            let target_cf = CFURLCreateWithString(
                std::ptr::null(),
                target_str.as_concrete_TypeRef(),
                std::ptr::null(),
            );
            if target_cf.is_null() {
                if let Ok(mut g) = worker_state.result.lock() {
                    *g = Some(PacResult::Failed("invalid target URL for PAC".to_string()));
                }
                worker_state.done.notify_all();
                return;
            }
            let target_cf: CFURL = TCFType::wrap_under_create_rule(target_cf);

            let raw_state = Arc::into_raw(worker_state.clone()) as *mut c_void;
            let mut ctx = CFStreamClientContext {
                version: 0,
                info: raw_state,
                retain: None,
                release: None,
                copy_description: None,
            };

            let source: CFRunLoopSourceRef = match &input {
                PacInput::Url(pac_url_str) => {
                    let pac_cf_str = CFString::new(pac_url_str);
                    let pac_cf_url = CFURLCreateWithString(
                        std::ptr::null(),
                        pac_cf_str.as_concrete_TypeRef(),
                        std::ptr::null(),
                    );
                    if pac_cf_url.is_null() {
                        drop(Arc::from_raw(raw_state as *const PacCallbackState));
                        if let Ok(mut g) = worker_state.result.lock() {
                            *g = Some(PacResult::Failed(format!("invalid PAC URL: {pac_url_str}")));
                        }
                        worker_state.done.notify_all();
                        return;
                    }
                    let pac_cf_url: CFURL = TCFType::wrap_under_create_rule(pac_cf_url);
                    CFNetworkExecuteProxyAutoConfigurationURL(
                        pac_cf_url.as_concrete_TypeRef(),
                        target_cf.as_concrete_TypeRef(),
                        pac_callback,
                        &mut ctx,
                    )
                }
                PacInput::Script(script) => {
                    let script_cf = CFString::new(script);
                    CFNetworkExecuteProxyAutoConfigurationScript(
                        script_cf.as_concrete_TypeRef(),
                        target_cf.as_concrete_TypeRef(),
                        pac_callback,
                        &mut ctx,
                    )
                }
            };

            if source.is_null() {
                drop(Arc::from_raw(raw_state as *const PacCallbackState));
                if let Ok(mut g) = worker_state.result.lock() {
                    *g = Some(PacResult::Failed(
                        "CFNetwork failed to start PAC evaluation".to_string(),
                    ));
                }
                worker_state.done.notify_all();
                return;
            }

            let rl = CFRunLoopGetCurrent();
            if let Ok(mut rl_guard) = worker_state.run_loop.lock() {
                *rl_guard = Some(rl as usize);
            }
            CFRunLoopAddSource(rl, source, kCFRunLoopDefaultMode);
            let secs = timeout.as_secs_f64().max(0.1);
            CFRunLoopRunInMode(kCFRunLoopDefaultMode, secs, 0);
            CFRunLoopRemoveSource(rl, source, kCFRunLoopDefaultMode);
            CFRunLoopSourceInvalidate(source);
            core_foundation::base::CFRelease(source as *const c_void);
            if let Ok(mut rl_guard) = worker_state.run_loop.lock() {
                *rl_guard = None;
            }
            if let Ok(mut g) = worker_state.result.lock() {
                if g.is_none() {
                    *g = Some(PacResult::Failed("PAC evaluation timed out".to_string()));
                }
            }
            worker_state.done.notify_all();
            drop(Arc::from_raw(raw_state as *const PacCallbackState));
        });

    if let Err(err) = spawned {
        return PacResult::Failed(format!("failed to spawn PAC evaluator: {err}"));
    }

    let mut guard = state.result.lock().unwrap();
    while guard.is_none() {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return PacResult::Failed("PAC evaluation timed out".to_string());
        };
        let (next, wait_res) = state.done.wait_timeout(guard, remaining).unwrap();
        guard = next;
        if wait_res.timed_out() && guard.is_none() {
            return PacResult::Failed("PAC evaluation timed out".to_string());
        }
    }
    guard
        .take()
        .unwrap_or_else(|| PacResult::Failed("PAC evaluation produced no result".to_string()))
}

/// Evaluate a list of CFNetwork proxy dictionaries in order (handling PAC URL,
/// PAC script, explicit HTTP/HTTPS/SOCKS, and DIRECT / kCFProxyTypeNone).
fn resolve_proxy_array(
    proxies: &CFArray<CFDictionary<CFString, CFType>>,
    url: &Url,
    pac_timeout: Duration,
) -> ProxyResolution {
    let mut last_pac_error: Option<String> = None;

    for index in 0..proxies.len() {
        let Some(entry) = proxies.get(index) else {
            continue;
        };
        if let Some(static_entry) = parse_static_entry(&entry) {
            match static_entry {
                PacEntry::Direct => return ProxyResolution::Direct,
                PacEntry::Proxy(proxy_url) => return ProxyResolution::Proxy(proxy_url),
                PacEntry::Unsupported => continue,
            }
        }

        let pac_input = unsafe {
            let Some(kind) = entry
                .find(kCFProxyTypeKey)
                .and_then(|v| v.downcast::<CFString>())
            else {
                continue;
            };
            if kind == CFString::wrap_under_get_rule(kCFProxyTypeAutoConfigurationURL) {
                entry
                    .find(kCFProxyAutoConfigurationURLKey)
                    .and_then(|v| v.downcast::<CFURL>())
                    .map(|u| PacInput::Url(u.get_string().to_string()))
            } else if kind == CFString::wrap_under_get_rule(kCFProxyTypeAutoConfigurationJavaScript)
            {
                entry
                    .find(kCFProxyAutoConfigurationJavaScriptKey)
                    .and_then(|v| v.downcast::<CFString>())
                    .map(|s| PacInput::Script(s.to_string()))
            } else {
                None
            }
        };

        let Some(pac_input) = pac_input else {
            continue;
        };

        match evaluate_pac(pac_input, url.as_str().to_string(), pac_timeout) {
            PacResult::Proxies(entries) => {
                for item in entries {
                    match item {
                        PacEntry::Direct => return ProxyResolution::Direct,
                        PacEntry::Proxy(proxy_url) => return ProxyResolution::Proxy(proxy_url),
                        PacEntry::Unsupported => continue,
                    }
                }
            }
            PacResult::Failed(reason) => {
                last_pac_error = Some(reason);
                // Fall through to try any remaining static proxy entries (HTTP/HTTPS/SOCKS)
                // returned by CFNetworkCopyProxiesForURL.
            }
        }
    }

    match last_pac_error {
        Some(err) => ProxyResolution::Error(err),
        None => ProxyResolution::Direct,
    }
}

/// Resolve the macOS system proxy route for `url`, honoring bypass rules (`ExceptionsList`),
/// PAC URLs/scripts (with bounded timeout), `DIRECT` results, and HTTP/HTTPS/SOCKS fallback order.
pub fn resolve_proxy_for_url(url: &Url) -> ProxyResolution {
    resolve_proxy_for_url_with_timeout(url, PAC_TIMEOUT)
}

/// Same as `resolve_proxy_for_url`, with an explicit PAC evaluation timeout.
pub fn resolve_proxy_for_url_with_timeout(url: &Url, pac_timeout: Duration) -> ProxyResolution {
    unsafe {
        let settings = CFNetworkCopySystemProxySettings();
        if settings.is_null() {
            return ProxyResolution::Direct;
        }
        let settings: CFDictionary = TCFType::wrap_under_create_rule(settings);
        let source = CFString::new(url.as_str());
        let target = CFURLCreateWithString(
            std::ptr::null(),
            source.as_concrete_TypeRef(),
            std::ptr::null(),
        );
        if target.is_null() {
            return ProxyResolution::Direct;
        }
        let target: CFURL = TCFType::wrap_under_create_rule(target);
        let proxies = CFNetworkCopyProxiesForURL(
            target.as_concrete_TypeRef(),
            settings.as_concrete_TypeRef(),
        );
        if proxies.is_null() {
            return ProxyResolution::Direct;
        }
        let proxies: CFArray<CFDictionary<CFString, CFType>> =
            TCFType::wrap_under_create_rule(proxies);
        resolve_proxy_array(&proxies, url, pac_timeout)
    }
}

/// Evaluate a PAC script string directly against `url` with a bounded timeout.
pub fn evaluate_pac_script_for_url(
    script: &str,
    url: &Url,
    timeout: Duration,
) -> ProxyResolution {
    match evaluate_pac(
        PacInput::Script(script.to_string()),
        url.as_str().to_string(),
        timeout,
    ) {
        PacResult::Proxies(entries) => {
            for item in entries {
                match item {
                    PacEntry::Direct => return ProxyResolution::Direct,
                    PacEntry::Proxy(proxy_url) => return ProxyResolution::Proxy(proxy_url),
                    PacEntry::Unsupported => continue,
                }
            }
            ProxyResolution::Direct
        }
        PacResult::Failed(err) => ProxyResolution::Error(err),
    }
}

/// Resolve the system proxy URL for `url` (returns `None` on `DIRECT` or error).
pub fn proxy_for_url(url: &Url) -> Option<Url> {
    match resolve_proxy_for_url(url) {
        ProxyResolution::Proxy(proxy) => Some(proxy),
        ProxyResolution::Direct | ProxyResolution::Error(_) => None,
    }
}

pub(crate) fn system_proxy() -> Option<reqwest::Proxy> {
    // Reqwest already honors conventional environment proxy variables. Only
    // consult macOS when neither the host nor the process supplied a proxy.
    if [
        "HTTP_PROXY",
        "http_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
    ]
    .iter()
    .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
    {
        return None;
    }
    Some(reqwest::Proxy::custom(proxy_for_url).no_proxy(reqwest::NoProxy::from_env()))
}
