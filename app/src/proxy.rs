//! Which proxy, if any, reaches an OpenBoard server.
//!
//! `HTTPS_PROXY`, `ALL_PROXY` and `NO_PROXY` come first, as everywhere. On Windows, without them, the
//! system's settings apply, as in a browser: the manual proxy and its bypass list from Settings ›
//! Network › Proxy, or a setup script (PAC) and automatic detection (WPAD), which Windows itself
//! evaluates (WinHTTP). A company proxy can't reach your tailnet or your home network, so for those
//! addresses a direct connection is tried first; for others, the proxy first. Whichever reaches the
//! server is kept (see `Remote::open`).

use ureq::Proxy;

/// The ways to try to reach `url`, best first: `None` is a direct connection.
pub fn routes(url: &str) -> Vec<Option<Proxy>> {
    let proxy = Proxy::try_from_env().or_else(|| system(url).and_then(|address| Proxy::new(&address).ok()));
    match proxy {
        None => vec![None],
        Some(proxy) if prefers_direct(&host(url)) => vec![None, Some(proxy)],
        Some(proxy) => vec![Some(proxy), None],
    }
}

/// The host of an address such as `https://openboard.tail1234.ts.net:443/api`.
fn host(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let authority = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => authority.split(':').next().unwrap_or_default(),
    };
    host.to_ascii_lowercase()
}

/// Addresses a proxy at work can't reach: this computer, the home network, and the tailnet
/// (MagicDNS names and Tailscale's 100.64.0.0/10 addresses).
fn prefers_direct(host: &str) -> bool {
    if host == "localhost" || host.ends_with(".ts.net") || host.ends_with(".local") || !host.contains(['.', ':']) {
        return true;
    }
    match host.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(ip)) => {
            let [a, b, ..] = ip.octets();
            ip.is_loopback() || ip.is_private() || ip.is_link_local() || (a == 100 && (64..128).contains(&b))
        }
        Ok(std::net::IpAddr::V6(ip)) => ip.is_loopback() || (ip.segments()[0] & 0xfe00) == 0xfc00,
        Err(_) => false,
    }
}

/// One entry of a Windows proxy list, as an address ureq takes: `host:port`, or the `https=` (else
/// `http=`) part of a per-protocol list such as `http=a:80;https=b:443`. SOCKS-only setups give none.
#[cfg_attr(not(windows), allow(dead_code))]
fn pick(list: &str) -> Option<String> {
    let entries: Vec<&str> = list.split([';', ' ']).map(str::trim).filter(|e| !e.is_empty()).collect();
    let named = |scheme: &str| entries.iter().find_map(|e| e.strip_prefix(scheme).map(str::to_string));
    let chosen = named("https=")
        .or_else(|| named("http="))
        .or_else(|| entries.iter().find(|e| !e.contains('=')).map(|e| e.to_string()))?;
    Some(if chosen.contains("://") { chosen } else { format!("http://{chosen}") })
}

/// Whether Windows' bypass list (`<local>;*.corp.example;10.*`) says `host` goes direct.
#[cfg_attr(not(windows), allow(dead_code))]
fn bypassed(list: &str, host: &str) -> bool {
    list.split([';', ' ', ',']).map(|e| e.trim().to_ascii_lowercase()).filter(|e| !e.is_empty()).any(|entry| {
        if entry == "<local>" {
            return !host.contains('.');
        }
        let entry = entry.split_once("://").map_or(entry.as_str(), |(_, rest)| rest).to_string();
        wildcard(&entry, host)
    })
}

/// `*` matches any run of characters; nothing else is special.
fn wildcard(pattern: &str, text: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == text;
    }
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    if !text.starts_with(first) || text.len() < first.len() + last.len() || !text.ends_with(last) {
        return false;
    }
    let mut rest = &text[first.len()..text.len() - last.len()];
    for part in &parts[1..parts.len() - 1] {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    true
}

#[cfg(not(windows))]
fn system(_url: &str) -> Option<String> {
    None
}

/// The proxy Windows would use for `url`, as `http://host:port`.
#[cfg(windows)]
fn system(url: &str) -> Option<String> {
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::Networking::WinHttp::*;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }
    /// Reads a string WinHTTP allocated, and frees it.
    unsafe fn take(pointer: *mut u16) -> Option<String> {
        if pointer.is_null() {
            return None;
        }
        let mut length = 0;
        while unsafe { *pointer.add(length) } != 0 {
            length += 1;
        }
        let text = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(pointer, length) });
        unsafe { GlobalFree(pointer.cast()) };
        Some(text).filter(|t| !t.trim().is_empty())
    }

    let mut settings = WINHTTP_CURRENT_USER_IE_PROXY_CONFIG::default();
    if unsafe { WinHttpGetIEProxyConfigForCurrentUser(&mut settings) } == 0 {
        return None;
    }
    let auto_detect = settings.fAutoDetect != 0;
    let script = unsafe { take(settings.lpszAutoConfigUrl) };
    let manual = unsafe { take(settings.lpszProxy) };
    let bypass = unsafe { take(settings.lpszProxyBypass) };

    // A setup script or automatic detection: let Windows work out the answer for this address.
    if auto_detect || script.is_some() {
        let agent = wide("OpenBoard");
        let session =
            unsafe { WinHttpOpen(agent.as_ptr(), WINHTTP_ACCESS_TYPE_NO_PROXY, std::ptr::null(), std::ptr::null(), 0) };
        if !session.is_null() {
            // Detection can stall on networks without WPAD; give up after a few seconds.
            unsafe { WinHttpSetTimeouts(session, 3000, 3000, 3000, 3000) };
            let script_wide = script.as_deref().map(wide);
            let mut options = WINHTTP_AUTOPROXY_OPTIONS::default();
            if let Some(script) = &script_wide {
                options.dwFlags |= WINHTTP_AUTOPROXY_CONFIG_URL;
                options.lpszAutoConfigUrl = script.as_ptr();
            }
            if auto_detect {
                options.dwFlags |= WINHTTP_AUTOPROXY_AUTO_DETECT;
                options.dwAutoDetectFlags = WINHTTP_AUTO_DETECT_TYPE_DHCP | WINHTTP_AUTO_DETECT_TYPE_DNS_A;
            }
            options.fAutoLogonIfChallenged = 1;
            let target = wide(url);
            let mut info = WINHTTP_PROXY_INFO::default();
            let found = unsafe { WinHttpGetProxyForUrl(session, target.as_ptr(), &mut options, &mut info) } != 0;
            unsafe { WinHttpCloseHandle(session) };
            if found {
                let proxy = unsafe { take(info.lpszProxy) };
                let _ = unsafe { take(info.lpszProxyBypass) };
                // The script decided: through this proxy, or (DIRECT) none.
                return match info.dwAccessType {
                    WINHTTP_ACCESS_TYPE_NAMED_PROXY => proxy.as_deref().and_then(pick),
                    _ => None,
                };
            }
        }
    }

    // The manual proxy, unless the bypass list names this address.
    let manual = manual?;
    if bypass.as_deref().is_some_and(|list| bypassed(list, &host(url))) {
        return None;
    }
    pick(&manual)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_come_out_of_addresses() {
        assert_eq!(host("https://OpenBoard.tail1234.ts.net/api/state"), "openboard.tail1234.ts.net");
        assert_eq!(host("http://192.168.1.20:7420"), "192.168.1.20");
        assert_eq!(host("http://[fd7a:115c::1]:7420/"), "fd7a:115c::1");
    }

    #[test]
    fn the_tailnet_and_home_network_go_direct_first() {
        for host in ["openboard.tail1234.ts.net", "100.101.102.103", "192.168.1.20", "10.0.0.5", "nas", "localhost"] {
            assert!(prefers_direct(host), "{host}");
        }
        for host in ["openboard.example.com", "8.8.8.8", "100.200.1.1"] {
            assert!(!prefers_direct(host), "{host}");
        }
    }

    #[test]
    fn windows_proxy_lists_are_read() {
        assert_eq!(pick("proxy.corp:8080").as_deref(), Some("http://proxy.corp:8080"));
        assert_eq!(pick("http=a:80;https=b:443").as_deref(), Some("http://b:443"));
        assert_eq!(pick("http=a:80").as_deref(), Some("http://a:80"));
        assert_eq!(pick("socks=s:1080"), None);
        assert_eq!(pick("PROXY-A:3128; proxy-b:3128").as_deref(), Some("http://PROXY-A:3128"));
    }

    #[test]
    fn bypass_lists_match_like_windows() {
        let list = "<local>;*.corp.example;10.*";
        assert!(bypassed(list, "intranet"));
        assert!(bypassed(list, "wiki.corp.example"));
        assert!(bypassed(list, "10.1.2.3"));
        assert!(!bypassed(list, "openboard.example.com"));
        assert!(wildcard("a*b*c", "axxbyyc"));
        assert!(!wildcard("a*b*c", "axxc"));
    }

    #[test]
    fn without_a_proxy_there_is_one_direct_route() {
        if Proxy::try_from_env().is_none() {
            assert!(matches!(routes("https://openboard.example.com").as_slice(), [None]));
        }
    }
}
