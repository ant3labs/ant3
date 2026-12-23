use core_foundation::{
    array::{CFArray, CFArrayRef},
    base::{CFType, TCFType},
    dictionary::{CFDictionary, CFDictionaryRef},
    number::CFNumber,
    string::{CFString, CFStringRef},
    url::{CFURLCreateWithString, CFURLRef, CFURL},
};
use url::Url;

#[link(name = "CFNetwork", kind = "framework")]
extern "C" {
    fn CFNetworkCopySystemProxySettings() -> CFDictionaryRef;
    fn CFNetworkCopyProxiesForURL(url: CFURLRef, settings: CFDictionaryRef) -> CFArrayRef;
    static kCFProxyTypeKey: CFStringRef;
    static kCFProxyTypeHTTP: CFStringRef;
    static kCFProxyTypeHTTPS: CFStringRef;
    static kCFProxyHostNameKey: CFStringRef;
    static kCFProxyPortNumberKey: CFStringRef;
}

/// Resolve the system's static proxy for this destination, including its
/// bypass rules. CFNetwork returns PAC descriptors without evaluating them.
pub fn proxy_for_url(url: &Url) -> Option<Url> {
    unsafe {
        let settings = CFNetworkCopySystemProxySettings();
        if settings.is_null() {
            return None;
        }
        let settings: CFDictionary = TCFType::wrap_under_create_rule(settings);
        let source = CFString::new(url.as_str());
        let target = CFURLCreateWithString(
            std::ptr::null(),
            source.as_concrete_TypeRef(),
            std::ptr::null(),
        );
        if target.is_null() {
            return None;
        }
        let target: CFURL = TCFType::wrap_under_create_rule(target);
        let proxies = CFNetworkCopyProxiesForURL(
            target.as_concrete_TypeRef(),
            settings.as_concrete_TypeRef(),
        );
        if proxies.is_null() {
            return None;
        }
        let proxies: CFArray<CFDictionary<CFString, CFType>> =
            TCFType::wrap_under_create_rule(proxies);
        let first = proxies.get(0)?;
        let kind = first.find(kCFProxyTypeKey)?.downcast::<CFString>()?;
        if kind != CFString::wrap_under_get_rule(kCFProxyTypeHTTP)
            && kind != CFString::wrap_under_get_rule(kCFProxyTypeHTTPS)
        {
            return None;
        }
        let host = first
            .find(kCFProxyHostNameKey)?
            .downcast::<CFString>()?
            .to_string();
        let port = u16::try_from(
            first
                .find(kCFProxyPortNumberKey)?
                .downcast::<CFNumber>()?
                .to_i32()?,
        )
        .ok()?;
        let mut proxy = Url::parse("http://localhost").ok()?;
        proxy.set_host(Some(&host)).ok()?;
        proxy.set_port(Some(port)).ok()?;
        Some(proxy)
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
