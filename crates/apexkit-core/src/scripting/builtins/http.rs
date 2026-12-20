use base64::{Engine as _, engine::general_purpose::STANDARD};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use rquickjs::function::{Async, Opt};
use rquickjs::{Ctx, Exception, Function, Object, Value};
use rquickjs_serde::{from_value, to_value};
use serde_json::json;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, OnceLock, RwLock};

use super::super::context::ScriptContext;
use crate::realtime::EventScope;

// [CRITICAL PERFORMANCE FIX]: Use globally pooled HTTP clients to prevent File Descriptor & Socket exhaustion.
// Creating a new reqwest::Client per script execution leaks connection pools and quickly consumes all available TCP sockets.
// One client per (access level, redirect mode) keeps pooling while still letting
// the DNS resolver enforce a different policy per scope.
static HTTP_CLIENTS: OnceLock<std::sync::Mutex<HashMap<(u8, &'static str), reqwest::Client>>> =
    OnceLock::new();

static SCOPED_HTTP_SEMAPHORES: OnceLock<RwLock<HashMap<String, Arc<tokio::sync::Semaphore>>>> =
    OnceLock::new();

/// How much of the network a request may reach.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum NetAccess {
    /// Only globally routable addresses.
    PublicOnly,
    /// Public addresses plus loopback, for calls back into ApexKit's own port.
    LoopbackOnly,
    /// Anything: root scripts, or an operator allowlist match.
    All,
}

impl NetAccess {
    fn code(self) -> u8 {
        match self {
            NetAccess::PublicOnly => 0,
            NetAccess::LoopbackOnly => 1,
            NetAccess::All => 2,
        }
    }

    /// Whether a resolved address may be connected to for `host`.
    ///
    /// Loopback is only ever permitted for a name that *is* loopback, so a
    /// redirect to `rebind.example.com` that resolves to 127.0.0.1 is still
    /// refused.
    fn permits(self, host: &str, ip: IpAddr) -> bool {
        match self {
            NetAccess::All => true,
            NetAccess::LoopbackOnly => {
                !is_forbidden_ip(ip) || (ip.is_loopback() && is_loopback_name(host))
            }
            NetAccess::PublicOnly => !is_forbidden_ip(ip),
        }
    }
}

/// Addresses a script must not reach: metadata endpoints, private LANs, CGNAT.
fn is_forbidden_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local() // 169.254.0.0/16: AWS/GCP/Azure metadata
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || v4.is_documentation()
                || (o[0] == 100 && (o[1] & 0b1100_0000) == 64) // CGNAT 100.64.0.0/10
                || (o[0] == 192 && o[1] == 0 && o[2] == 0) // 192.0.0.0/24 IETF
                || (o[0] == 198 && (o[1] & 0xfe) == 18) // 198.18.0.0/15 benchmarking
        }
        IpAddr::V6(v6) => {
            let seg = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (seg[0] & 0xfe00) == 0xfc00 // ULA fc00::/7
                || (seg[0] & 0xffc0) == 0xfe80 // link-local fe80::/10
                || v6
                    .to_ipv4_mapped()
                    .is_some_and(|v4| is_forbidden_ip(IpAddr::V4(v4)))
        }
    }
}

/// Resolver that refuses names pointing at reserved address space.
///
/// Because reqwest resolves every hostname through this, a DNS record that
/// flips to 169.254.169.254 after the pre-flight check is still refused.
struct SsrfSafeResolver {
    access: NetAccess,
}

impl Resolve for SsrfSafeResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_string();
        let access = self.access;
        Box::pin(async move {
            let resolved = tokio::net::lookup_host((host.as_str(), 0))
                .await
                .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> {
                    format!("DNS lookup failed for '{host}': {e}").into()
                })?;

            let mut addrs: Vec<SocketAddr> = Vec::new();
            for addr in resolved {
                if !access.permits(&host, addr.ip()) {
                    // Reject the whole answer instead of filtering: a partially
                    // poisoned record set is a rebinding attempt, not a mistake.
                    return Err(format!(
                        "SSRF blocked: '{host}' resolves to reserved address {}",
                        addr.ip()
                    )
                    .into());
                }
                addrs.push(SocketAddr::new(addr.ip(), 0));
            }

            if addrs.is_empty() {
                return Err(format!("DNS returned no addresses for '{host}'").into());
            }
            Ok(Box::new(addrs.into_iter()) as Addrs)
        })
    }
}

fn net_policy_lists() -> (Vec<String>, Vec<String>) {
    let split = |key: &str| -> Vec<String> {
        std::env::var(key)
            .map(|raw| {
                raw.split([' ', ',', ';'])
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    };
    (split("APEXKIT_NET_ALLOW"), split("APEXKIT_NET_DENY"))
}

fn host_matches(host: &str, pattern: &str) -> bool {
    let p = pattern
        .trim()
        .trim_start_matches("*.")
        .trim_start_matches('.')
        .to_ascii_lowercase();
    if p.is_empty() {
        return false;
    }
    host == p || host.ends_with(&format!(".{p}"))
}

fn is_loopback_name(host: &str) -> bool {
    host == "localhost" || host.ends_with(".localhost")
}

fn is_internal_hostname(host: &str) -> bool {
    is_loopback_name(host)
        || host.ends_with(".internal")
        || host.ends_with(".local")
        || host.ends_with(".localdomain")
        || host.ends_with(".lan")
}

/// Decides what a request to `host:port` may reach.
///
/// `Ok(access)` on success, `Err(reason)` when the host is refused outright.
fn check_net_policy(
    host: &str,
    port: Option<u16>,
    is_root: bool,
    self_port: u16,
    allow: &[String],
    deny: &[String],
) -> Result<NetAccess, String> {
    let h = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();

    if deny.iter().any(|p| host_matches(&h, p)) {
        return Err(format!("Network request to '{host}' denied by APEXKIT_NET_DENY"));
    }

    if !allow.is_empty() {
        if allow.iter().any(|p| host_matches(&h, p)) {
            return Ok(NetAccess::All);
        }
        return Err(format!(
            "Network request to '{host}' is not in APEXKIT_NET_ALLOW"
        ));
    }

    if is_root {
        return Ok(NetAccess::All);
    }

    let self_loopback = port == Some(self_port);

    if let Ok(ip) = h.parse::<IpAddr>() {
        if ip.is_loopback() && self_loopback {
            return Ok(NetAccess::LoopbackOnly);
        }
        if is_forbidden_ip(ip) {
            return Err(format!(
                "SSRF blocked: '{host}' is a private or reserved address"
            ));
        }
        return Ok(NetAccess::PublicOnly);
    }

    if is_internal_hostname(&h) {
        if is_loopback_name(&h) && self_loopback {
            return Ok(NetAccess::LoopbackOnly);
        }
        return Err(format!("SSRF blocked: internal hostname '{host}'"));
    }

    Ok(NetAccess::PublicOnly)
}

fn get_http_semaphore(scope_str: &str) -> Arc<tokio::sync::Semaphore> {
    let limit = std::env::var("SCOPE_HTTP_LIMIT")
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(5); // Default to 5 concurrent fetch per scope

    let map = SCOPED_HTTP_SEMAPHORES.get_or_init(|| RwLock::new(HashMap::new()));

    if let Some(sem) = map.read().unwrap().get(scope_str) {
        return sem.clone();
    }

    let mut write_map = map.write().unwrap();
    if let Some(sem) = write_map.get(scope_str) {
        return sem.clone();
    }

    let new_sem = Arc::new(tokio::sync::Semaphore::new(limit));
    write_map.insert(scope_str.to_string(), new_sem.clone());
    new_sem
}

fn build_client(access: NetAccess, redirect_mode: Option<&str>) -> reqwest::Client {
    let policy = match redirect_mode {
        Some("manual") => reqwest::redirect::Policy::none(),
        Some("error") => {
            reqwest::redirect::Policy::custom(|attempt| attempt.error("Redirects not allowed"))
        }
        // Every hop is re-checked: a public host must not be able to 302 the
        // request into the metadata endpoint. `self_port` is 0 here, so a
        // redirect into loopback is refused even for a scoped script.
        _ => reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= 10 {
                return attempt.error("too many redirects");
            }
            let target = attempt.url().clone();
            let host = target.host_str().unwrap_or_default().to_string();
            let (allow, deny) = net_policy_lists();
            let is_root = access == NetAccess::All;
            let verdict = check_net_policy(
                &host,
                target.port_or_known_default(),
                is_root,
                0,
                &allow,
                &deny,
            );
            match verdict {
                Ok(NetAccess::All) | Ok(NetAccess::PublicOnly) => attempt.follow(),
                Ok(NetAccess::LoopbackOnly) => {
                    attempt.error("Redirects into loopback are not allowed")
                }
                Err(e) => attempt.error(e),
            }
        }),
    };

    reqwest::Client::builder()
        .redirect(policy)
        .dns_resolver(Arc::new(SsrfSafeResolver { access }))
        .pool_idle_timeout(std::time::Duration::from_secs(90))
        .pool_max_idle_per_host(50)
        .connect_timeout(std::time::Duration::from_secs(5)) // Fast fail bad hostnames/IPs
        .build()
        .unwrap()
}

fn get_client(access: NetAccess, redirect_mode: Option<&str>) -> reqwest::Client {
    let mode = match redirect_mode {
        Some("manual") => "manual",
        Some("error") => "error",
        _ => "follow",
    };
    let key = (access.code(), mode);

    let cache = HTTP_CLIENTS.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    if let Some(client) = cache.lock().unwrap().get(&key) {
        return client.clone();
    }

    let client = build_client(access, redirect_mode);
    cache.lock().unwrap().insert(key, client.clone());
    client
}

/// Scheme and host policy for one absolute URL.
fn classify_url(url: &str, is_root: bool, self_port: u16) -> Result<NetAccess, String> {
    let parsed = url::Url::parse(url).map_err(|e| format!("Invalid URL '{url}': {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(format!(
            "Blocked URL scheme '{}': only http and https are allowed",
            parsed.scheme()
        ));
    }
    let host = parsed.host_str().unwrap_or_default().to_string();
    let (allow, deny) = net_policy_lists();
    check_net_policy(
        &host,
        parsed.port_or_known_default(),
        is_root,
        self_port,
        &allow,
        &deny,
    )
}

/// Guard for remote `import "http(s)://..."` in the module loader.
///
/// The loader fetches over `ureq`, which resolves and follows redirects on its
/// own, so only the literal host is checked here.
pub(crate) fn guard_remote_url(url: &str, is_root: bool) -> Result<(), String> {
    classify_url(url, is_root, 0).map(|_| ())
}

async fn execute_http_request(
    url: String,
    method: String,
    headers_val: Option<HashMap<String, String>>,
    body_val: Option<serde_json::Value>,
    redirect_mode: Option<String>,
    timeout_ms: Option<u64>,
    task_id: Option<u64>,
    scope_str: String,
    is_root: bool,
    self_port: u16,
) -> Result<serde_json::Value, String> {
    // Pre-flight: refuse reserved targets before any socket is opened. The
    // resolver repeats this for DNS answers and the redirect policy for hops.
    let access = classify_url(&url, is_root, self_port)?;

    let sem = get_http_semaphore(&scope_str);

    // Acquire the permit. If the scope queues up too many requests, they wait here.
    // We add a 30s timeout to the queue itself to prevent script deadlocks.
    let _permit =
        match tokio::time::timeout(std::time::Duration::from_secs(30), sem.acquire()).await {
            Ok(Ok(p)) => p,
            _ => {
                return Err(format!(
                    "HTTP request rejected: Scope '{}' exceeded concurrent fetch limits.",
                    scope_str
                ));
            }
        };

    let client = get_client(access, redirect_mode.as_deref());

    let req_method = reqwest::Method::from_bytes(method.as_bytes()).unwrap_or(reqwest::Method::GET);

    let mut req_builder = client.request(req_method, &url);

    // Apply timeout strictly to the Request object.
    // Allow scopes to control their timeout, capped to 5 minutes (300,000 ms) instead of 60 seconds.
    let final_timeout = timeout_ms.unwrap_or(15_000).clamp(1, 300_000);
    req_builder = req_builder.timeout(std::time::Duration::from_millis(final_timeout));

    if let Some(h_map) = headers_val {
        for (k, v) in h_map {
            req_builder = req_builder.header(&k, v);
        }
    }

    if let Some(b) = body_val {
        if let Some(s) = b.as_str() {
            req_builder = req_builder.body(s.to_string());
        } else {
            req_builder = req_builder.json(&b);
        }
    }

    if let Some(id) = task_id {
        crate::scripting::scheduler::get_quantum_scheduler().pause_for_io(id);
    }

    let start_time = std::time::Instant::now();
    let res_result = req_builder.send().await;
    let wall_time = start_time.elapsed().as_millis() as u64;

    if let Some(id) = task_id {
        crate::scripting::scheduler::get_quantum_scheduler().resume_from_io(id);
    }

    match res_result {
        Ok(res) => {
            let status = res.status().as_u16();
            let status_text = res.status().canonical_reason().unwrap_or("").to_string();
            let final_url = res.url().to_string();

            let mut res_headers = serde_json::Map::new();
            for (name, value) in res.headers() {
                res_headers.insert(
                    name.as_str().to_string(),
                    json!(value.to_str().unwrap_or("")),
                );
            }

            let bytes = res.bytes().await.unwrap_or_default();
            let body_b64 = STANDARD.encode(&bytes);
            let body_text = String::from_utf8_lossy(&bytes).to_string();

            Ok(json!({
                "ok": (200..300).contains(&status),
                "status": status,
                "statusText": status_text,
                "url": final_url,
                "headers": res_headers,
                "body": body_text,
                "body_b64": body_b64,
                "wallTime": wall_time
            }))
        }
        Err(e) => Err(format!("Network Error: {}", e)),
    }
}

pub fn register_fetch<'js>(ctx: &Ctx<'js>, app_ctx: Arc<dyn ScriptContext>) -> Result<(), String> {
    let globals = ctx.globals();
    let app_fetch = app_ctx.clone();

    let fetch_fn = Function::new(
        ctx.clone(),
        Async(
            move |js_ctx: Ctx<'js>, url: String, Opt(opts_val): Opt<Value<'js>>| {
                let app = app_fetch.clone();
                async move {
                    let task_id: Option<u64> = js_ctx.globals().get("__TASK_ID").ok();
                    let scope = app.get_scope();
                    let scope_str = match &scope {
                        EventScope::Root => "root".to_string(),
                        EventScope::Tenant(id) => format!("tenant:{}", id),
                        EventScope::Sandbox(id) => format!("sandbox:{}", id),
                        _ => "root".to_string(),
                    };
                    let is_root = matches!(scope, EventScope::Root);
                    let self_port = app.get_port();

                    let mut method = "GET".to_string();
                    let mut headers = None;
                    let mut body = None;
                    let mut redirect = None;
                    let mut timeout_ms = None;

                    if let Some(v) = opts_val {
                        if let Ok(opts) = from_value::<serde_json::Value>(v) {
                            if let Some(m) = opts.get("method").and_then(|v| v.as_str()) {
                                method = m.to_string();
                            }
                            if let Some(h) = opts.get("headers") {
                                if let Ok(h_map) =
                                    serde_json::from_value::<HashMap<String, String>>(h.clone())
                                {
                                    headers = Some(h_map);
                                }
                            }
                            body = opts.get("body").cloned();
                            if let Some(r) = opts.get("redirect").and_then(|v| v.as_str()) {
                                redirect = Some(r.to_string());
                            }
                            if let Some(t) = opts.get("timeout").and_then(|v| v.as_u64()) {
                                timeout_ms = Some(t);
                            }
                        }
                    }

                    let res = match execute_http_request(
                        url,
                        method,
                        headers,
                        body,
                        redirect,
                        timeout_ms,
                        task_id,
                        scope_str,
                        is_root,
                        self_port,
                    )
                    .await
                    {
                        Ok(r) => r,
                        Err(e) => {
                            let js_err = Exception::from_message(js_ctx.clone(), &e).unwrap();
                            return Err(js_ctx.throw(js_err.into()));
                        }
                    };

                    to_value(js_ctx.clone(), &res).map_err(|_| {
                        let js_err = Exception::from_message(
                            js_ctx.clone(),
                            "Failed to serialize fetch result",
                        )
                        .unwrap();
                        js_ctx.throw(js_err.into())
                    })
                }
            },
        ),
    )
    .map_err(|e| e.to_string())?;

    globals
        .set("$__native_fetch", fetch_fn)
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn register_http<'js>(ctx: &Ctx<'js>, app_ctx: Arc<dyn ScriptContext>) -> Result<(), String> {
    let globals = ctx.globals();
    let http_obj = Object::new(ctx.clone()).map_err(|e| e.to_string())?;

    let app_get = app_ctx.clone();
    let get_fn = Function::new(
        ctx.clone(),
        Async(move |js_ctx: Ctx<'js>, url: String| {
            let app = app_get.clone();
            async move {
                let task_id: Option<u64> = js_ctx.globals().get("__TASK_ID").ok();
                let scope = app.get_scope();
                let scope_str = match &scope {
                    EventScope::Root => "root".to_string(),
                    EventScope::Tenant(id) => format!("tenant:{}", id),
                    EventScope::Sandbox(id) => format!("sandbox:{}", id),
                    _ => "root".to_string(),
                };
                let is_root = matches!(scope, EventScope::Root);
                let self_port = app.get_port();
                let res = match execute_http_request(
                    url,
                    "GET".to_string(),
                    None,
                    None,
                    None,
                    None,
                    task_id,
                    scope_str,
                    is_root,
                    self_port,
                )
                .await
                {
                    Ok(r) => r,
                    Err(e) => {
                        let js_err = Exception::from_message(js_ctx.clone(), &e).unwrap();
                        return Err(js_ctx.throw(js_err.into()));
                    }
                };

                let body = res
                    .get("body")
                    .and_then(|b| b.as_str())
                    .unwrap_or("")
                    .to_string();

                Ok::<String, rquickjs::Error>(body)
            }
        }),
    )
    .map_err(|e| e.to_string())?;

    let app_post = app_ctx.clone();
    let post_fn = Function::new(
        ctx.clone(),
        Async(move |js_ctx: Ctx<'js>, url: String, body_val: Value<'js>| {
            let app = app_post.clone();
            async move {
                let task_id: Option<u64> = js_ctx.globals().get("__TASK_ID").ok();
                let scope = app.get_scope();
                let scope_str = match &scope {
                    EventScope::Root => "root".to_string(),
                    EventScope::Tenant(id) => format!("tenant:{}", id),
                    EventScope::Sandbox(id) => format!("sandbox:{}", id),
                    _ => "root".to_string(),
                };
                let is_root = matches!(scope, EventScope::Root);
                let self_port = app.get_port();
                let body_json: serde_json::Value = from_value(body_val).unwrap_or(json!({}));
                let res = match execute_http_request(
                    url,
                    "POST".to_string(),
                    None,
                    Some(body_json),
                    None,
                    None,
                    task_id,
                    scope_str,
                    is_root,
                    self_port,
                )
                .await
                {
                    Ok(r) => r,
                    Err(e) => {
                        let js_err = Exception::from_message(js_ctx.clone(), &e).unwrap();
                        return Err(js_ctx.throw(js_err.into()));
                    }
                };

                let body = res
                    .get("body")
                    .and_then(|b| b.as_str())
                    .unwrap_or("")
                    .to_string();

                Ok::<String, rquickjs::Error>(body)
            }
        }),
    )
    .map_err(|e| e.to_string())?;

    http_obj.set("get", get_fn).map_err(|e| e.to_string())?;
    http_obj.set("post", post_fn).map_err(|e| e.to_string())?;

    globals.set("$http", http_obj).map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod net_policy_tests {
    use super::*;

    const SELF_PORT: u16 = 5000;

    fn access(host: &str, port: Option<u16>, is_root: bool) -> Result<NetAccess, String> {
        check_net_policy(host, port, is_root, SELF_PORT, &[], &[])
    }

    #[test]
    fn metadata_and_private_ranges_are_forbidden() {
        let reserved = [
            "169.254.169.254",
            "127.0.0.1",
            "10.1.2.3",
            "172.16.5.4",
            "192.168.0.9",
            "0.0.0.0",
            "100.64.1.1",
            "::1",
            "fd00::1",
            "fe80::1",
            "::ffff:127.0.0.1",
        ];
        for raw in reserved {
            let ip = raw.parse().unwrap();
            assert!(is_forbidden_ip(ip), "{raw} must be refused");
        }
    }

    #[test]
    fn public_addresses_are_allowed() {
        for raw in ["1.1.1.1", "93.184.216.34", "2606:4700:4700::1111"] {
            let ip = raw.parse().unwrap();
            assert!(!is_forbidden_ip(ip), "{raw} must be allowed");
        }
    }

    #[test]
    fn scoped_scripts_cannot_reach_reserved_targets() {
        assert!(access("169.254.169.254", Some(80), false).is_err());
        assert!(access("127.0.0.1", Some(8080), false).is_err());
        assert!(access("localhost", Some(8080), false).is_err());
        assert!(access("metadata.internal", Some(80), false).is_err());
        assert!(access("printer.local", Some(80), false).is_err());
    }

    #[test]
    fn hex_and_octal_literals_normalise_before_the_check() {
        // WHATWG URL parsing turns 0x7f000001 into 127.0.0.1, so the literal
        // check sees the real address and refuses it.
        for raw in [
            "http://0x7f000001/",
            "http://0177.0.0.1/",
            "http://2130706433/",
        ] {
            let parsed = url::Url::parse(raw).unwrap();
            assert_eq!(parsed.host_str().unwrap(), "127.0.0.1");
            let port = parsed.port_or_known_default();
            assert!(access(parsed.host_str().unwrap(), port, false).is_err());
        }
    }

    #[test]
    fn scoped_scripts_may_call_their_own_server() {
        let loopback = access("127.0.0.1", Some(SELF_PORT), false);
        assert_eq!(loopback.unwrap(), NetAccess::LoopbackOnly);

        let named = access("localhost", Some(SELF_PORT), false);
        assert_eq!(named.unwrap(), NetAccess::LoopbackOnly);

        // A different port on loopback is still another service.
        assert!(access("localhost", Some(5432), false).is_err());
    }

    #[test]
    fn root_scripts_reach_everything() {
        let metadata = access("169.254.169.254", Some(80), true);
        assert_eq!(metadata.unwrap(), NetAccess::All);
        assert_eq!(access("localhost", Some(8080), true).unwrap(), NetAccess::All);
    }

    #[test]
    fn allowlist_overrides_private_ranges() {
        let allow = vec!["internal.example.com".to_string()];
        let matched = check_net_policy(
            "api.internal.example.com",
            Some(443),
            false,
            SELF_PORT,
            &allow,
            &[],
        );
        assert_eq!(matched.unwrap(), NetAccess::All);

        let unmatched =
            check_net_policy("example.com", Some(443), false, SELF_PORT, &allow, &[]);
        assert!(unmatched.is_err(), "a non-matching host is refused");
    }

    #[test]
    fn denylist_wins_over_everything() {
        let deny = vec!["evil.example".to_string()];
        let blocked = check_net_policy("evil.example", Some(443), true, SELF_PORT, &[], &deny);
        assert!(blocked.is_err(), "root scripts honour the denylist too");
    }

    #[test]
    fn suffix_matching_does_not_leak_to_lookalike_domains() {
        assert!(host_matches("api.example.com", "example.com"));
        assert!(host_matches("api.example.com", "*.example.com"));
        assert!(host_matches("example.com", ".example.com"));
        assert!(!host_matches("notexample.com", "example.com"));
        assert!(!host_matches("example.com.evil.io", "example.com"));
    }
}
