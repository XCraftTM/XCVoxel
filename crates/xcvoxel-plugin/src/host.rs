//! Runs a plugin's program and answers its requests.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use rquickjs::function::{Args, Async, Func};
use rquickjs::{
    AsyncContext, AsyncRuntime, CatchResultExt, CaughtError, Ctx, Function, Module, Object,
};
use serde::Deserialize;
use serde_json::{Value, json};
use url::Url;
use xcvoxel_net::{HashAlgorithm, NetClient, hash_bytes};

use crate::manifest::{Permissions, SettingKind};
use crate::package::{InstalledPlugin, PluginError, PluginResult};

const MEMORY_LIMIT: usize = 64 * 1024 * 1024;
const STACK_LIMIT: usize = 512 * 1024;
const CALL_TIME: Duration = Duration::from_secs(10);
const ANSWER_LIMIT: usize = 16 * 1024 * 1024;
const PRELUDE: &str = include_str!("prelude.js");

/// Looks up a secret of the plugin in the system's keyring.
pub type SecretSource = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// What a plugin may do and what the user configured. Shared with the functions it can call.
struct Limits {
    id: String,
    permissions: Permissions,
    settings: BTreeMap<String, String>,
    secrets: SecretSource,
    net: NetClient,
}

/// Placeholder a plugin gets instead of a secret. It is replaced right before sending.
fn placeholder(key: &str) -> String {
    format!("{{{{secret:{key}}}}}")
}

impl Limits {
    fn fill_secrets(&self, text: &str) -> String {
        let mut filled = text.to_string();
        for key in &self.permissions.secrets {
            let placeholder = placeholder(key);
            if filled.contains(&placeholder) {
                filled = filled.replace(&placeholder, &(self.secrets)(key).unwrap_or_default());
            }
        }
        filled
    }

    async fn fetch(&self, raw: &str) -> Result<Value, String> {
        #[derive(Deserialize)]
        struct Request {
            url: String,
            method: String,
            #[serde(default)]
            headers: BTreeMap<String, String>,
            #[serde(default)]
            body: Option<String>,
        }
        let request: Request = serde_json::from_str(raw).map_err(|err| err.to_string())?;
        // Check first with the placeholder, so errors never contain the secret.
        let shown = request.url;
        Url::parse(&shown).map_err(|_| format!("'{shown}' is not a valid address"))?;
        let url = Url::parse(&self.fill_secrets(&shown))
            .map_err(|_| format!("'{shown}' is not a valid address"))?;
        if !self.permissions.allows(&url) {
            return Err(format!("the plugin may not contact {}", url.host_str().unwrap_or("this")));
        }
        let method = request.method.to_ascii_uppercase();
        if !matches!(method.as_str(), "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE") {
            return Err(format!("'{method}' is not a supported method"));
        }
        let headers = request
            .headers
            .into_iter()
            .map(|(name, value)| (name.to_ascii_lowercase(), self.fill_secrets(&value)))
            .collect();
        let body = request.body.map(|body| self.fill_secrets(&body).into_bytes());
        let permissions = self.permissions.clone();
        let allow = move |url: &Url| permissions.allows(url);
        let (status, headers, body) = self
            .net
            .request_raw(&method, url.as_str(), &headers, body, ANSWER_LIMIT, &allow)
            .await
            .map_err(|err| {
                tracing::debug!(plugin = self.id, %err, "plugin request failed");
                format!("could not load {shown}")
            })?;
        let headers: BTreeMap<String, String> = headers.into_iter().collect();
        Ok(json!({
            "status": status,
            "headers": headers,
            "body": String::from_utf8_lossy(&body),
        }))
    }
}

/// Calls that are running, with the time they have to be finished.
#[derive(Default)]
struct Calls {
    next: AtomicU64,
    deadlines: Mutex<BTreeMap<u64, Instant>>,
}

impl Calls {
    fn lock(&self) -> MutexGuard<'_, BTreeMap<u64, Instant>> {
        self.deadlines.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn overdue(&self) -> bool {
        let now = Instant::now();
        self.lock().values().any(|deadline| *deadline < now)
    }
}

struct RunningCall {
    calls: Arc<Calls>,
    id: u64,
    deadline: Instant,
}

impl RunningCall {
    fn start(calls: &Arc<Calls>, time: Duration) -> Self {
        let id = calls.next.fetch_add(1, Ordering::Relaxed);
        let deadline = Instant::now() + time;
        calls.lock().insert(id, deadline);
        Self { calls: calls.clone(), id, deadline }
    }
}

impl Drop for RunningCall {
    fn drop(&mut self) {
        self.calls.lock().remove(&self.id);
    }
}

/// A loaded program. It is thrown away after it ran too long or used too much memory.
struct Instance {
    context: AsyncContext,
    calls: Arc<Calls>,
}

pub struct PluginHost {
    script: String,
    limits: Arc<Limits>,
    call_time: Duration,
    instance: tokio::sync::Mutex<Option<Arc<Instance>>>,
}

impl PluginHost {
    /// Prepare an installed plugin. Its program is loaded with the first call.
    pub fn new(
        plugin: &InstalledPlugin,
        net: &NetClient,
        secrets: SecretSource,
    ) -> PluginResult<Self> {
        if !plugin.may_run() {
            return Err(PluginError::NotApproved);
        }
        let mut settings = BTreeMap::new();
        for setting in &plugin.manifest.settings {
            if setting.kind != SettingKind::Secret {
                let value = plugin.state.settings.get(&setting.key).unwrap_or(&setting.default);
                settings.insert(setting.key.clone(), value.clone());
            }
        }
        Ok(Self {
            script: plugin.script()?,
            limits: Arc::new(Limits {
                id: plugin.manifest.id.clone(),
                permissions: plugin.manifest.permissions.clone(),
                settings,
                secrets,
                net: net.clone(),
            }),
            call_time: CALL_TIME,
            instance: tokio::sync::Mutex::new(None),
        })
    }

    pub fn permissions(&self) -> &Permissions {
        &self.limits.permissions
    }

    pub fn fill_secrets(&self, text: &str) -> String {
        self.limits.fill_secrets(text)
    }

    async fn instance(&self) -> PluginResult<Arc<Instance>> {
        let mut slot = self.instance.lock().await;
        if let Some(instance) = &*slot {
            return Ok(instance.clone());
        }
        let failed = |err: rquickjs::Error| PluginError::Script(err.to_string());
        let runtime = AsyncRuntime::new().map_err(failed)?;
        runtime.set_memory_limit(MEMORY_LIMIT).await;
        runtime.set_max_stack_size(STACK_LIMIT).await;
        let calls = Arc::new(Calls::default());
        let watched = calls.clone();
        runtime.set_interrupt_handler(Some(Box::new(move || watched.overdue()))).await;
        let context = AsyncContext::full(&runtime).await.map_err(failed)?;

        let running = RunningCall::start(&calls, self.call_time);
        let limits = self.limits.clone();
        let script = self.script.clone();
        let loading = context.async_with(async |ctx| -> Result<(), String> {
            prepare(&ctx, &limits).catch(&ctx).map_err(message)?;
            let module =
                Module::declare(ctx.clone(), "plugin", script).catch(&ctx).map_err(message)?;
            let (module, loaded) = module.eval().catch(&ctx).map_err(message)?;
            loaded.into_future::<()>().await.catch(&ctx).map_err(message)?;
            let exports = module.namespace().catch(&ctx).map_err(message)?;
            ctx.globals().set("__exports", exports).catch(&ctx).map_err(message)?;
            Ok(())
        });
        match tokio::time::timeout_at(running.deadline.into(), flatten(loading)).await {
            Err(_) => return Err(PluginError::Timeout),
            Ok(Err(_)) if calls.overdue() => return Err(PluginError::Timeout),
            Ok(result) => result.map_err(PluginError::Script)?,
        }
        drop(running);
        let instance = Arc::new(Instance { context, calls });
        *slot = Some(instance.clone());
        Ok(instance)
    }

    /// Call one of the plugin's exported functions with JSON values.
    pub async fn call(&self, function: &'static str, args: Vec<Value>) -> PluginResult<Value> {
        let instance = self.instance().await?;
        let running = RunningCall::start(&instance.calls, self.call_time);
        let args: Vec<String> = args.iter().map(ToString::to_string).collect();
        let call = instance.context.async_with(async |ctx| -> Result<Option<String>, String> {
            invoke(&ctx, function, args).await.catch(&ctx).map_err(message)
        });
        let result = tokio::time::timeout_at(running.deadline.into(), flatten(call)).await;
        let timed_out = result.is_err() || instance.calls.overdue();
        let out_of_memory = matches!(&result, Ok(Err(text)) if text.contains("out of memory"));
        if timed_out || out_of_memory {
            let mut slot = self.instance.lock().await;
            if slot.as_ref().is_some_and(|current| Arc::ptr_eq(current, &instance)) {
                *slot = None;
            }
        }
        match result {
            _ if timed_out => Err(PluginError::Timeout),
            Err(_) => Err(PluginError::Timeout),
            Ok(Err(text)) => Err(PluginError::Script(text)),
            Ok(Ok(None)) => Err(PluginError::MissingFunction(function)),
            Ok(Ok(Some(raw))) => {
                serde_json::from_str(&raw).map_err(|err| PluginError::Script(err.to_string()))
            }
        }
    }
}

/// Errors of the program and of its background jobs in one.
async fn flatten<T, E: std::fmt::Display>(
    call: impl Future<Output = Result<Result<T, String>, E>>,
) -> Result<T, String> {
    call.await.unwrap_or_else(|err| Err(err.to_string()))
}

fn message(error: CaughtError<'_>) -> String {
    match error {
        CaughtError::Exception(exception) => {
            let text = exception.message().unwrap_or_default();
            let place = exception.stack().unwrap_or_default();
            match place.lines().next().map(str::trim).filter(|line| !line.is_empty()) {
                Some(line) => format!("{text} ({line})"),
                None => text,
            }
        }
        CaughtError::Value(value) => value
            .as_string()
            .and_then(|text| text.to_string().ok())
            .unwrap_or_else(|| "unknown error".to_string()),
        CaughtError::Error(error) => error.to_string(),
    }
}

/// Hand the `xc` object to the program.
fn prepare<'js>(ctx: &Ctx<'js>, limits: &Arc<Limits>) -> rquickjs::Result<()> {
    let host = Object::new(ctx.clone())?;
    let shared = limits.clone();
    let fetch = move |raw: String| {
        let limits = shared.clone();
        async move {
            let answer = match limits.fetch(&raw).await {
                Ok(answer) => answer,
                Err(error) => json!({ "error": error }),
            };
            answer.to_string()
        }
    };
    host.set("fetch", Func::from(Async(fetch)))?;
    host.set(
        "hash",
        Func::from(|algorithm: String, text: String| {
            let algorithm = match algorithm.as_str() {
                "sha1" => HashAlgorithm::Sha1,
                "sha512" => HashAlgorithm::Sha512,
                _ => HashAlgorithm::Sha256,
            };
            hash_bytes(text.as_bytes(), algorithm)
        }),
    )?;
    host.set("base64Encode", Func::from(|text: String| BASE64.encode(text)))?;
    host.set(
        "base64Decode",
        Func::from(|text: String| {
            let bytes = BASE64.decode(text.trim()).unwrap_or_default();
            String::from_utf8_lossy(&bytes).into_owned()
        }),
    )?;
    let shared = limits.clone();
    host.set("setting", Func::from(move |key: String| shared.settings.get(&key).cloned()))?;
    let shared = limits.clone();
    host.set(
        "secret",
        Func::from(move |key: String| {
            let known = shared.permissions.secrets.contains(&key);
            (known && (shared.secrets)(&key).is_some()).then(|| placeholder(&key))
        }),
    )?;
    let id = limits.id.clone();
    host.set(
        "log",
        Func::from(move |text: String| {
            let text: String = text.chars().take(2000).collect();
            tracing::info!(plugin = id, "{text}");
        }),
    )?;
    ctx.eval::<Function, _>(PRELUDE)?.call::<_, ()>((host,))
}

/// `None` if the plugin does not export the function.
async fn invoke<'js>(
    ctx: &Ctx<'js>,
    function: &str,
    args: Vec<String>,
) -> rquickjs::Result<Option<String>> {
    let exports: Object = ctx.globals().get("__exports")?;
    let Some(function) = exports.get::<_, Option<Function>>(function)? else { return Ok(None) };
    let mut values = Args::new(ctx.clone(), args.len());
    for arg in args {
        values.push_arg(ctx.json_parse(arg)?)?;
    }
    let returned: rquickjs::Value = function.call_arg(values)?;
    let value = match returned.as_promise() {
        Some(promise) => promise.clone().into_future::<rquickjs::Value>().await?,
        None => returned,
    };
    let text = ctx.json_stringify(value)?;
    Ok(Some(text.map(|text| text.to_string()).transpose()?.unwrap_or_else(|| "null".into())))
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    fn host(script: &str, hosts: &[&str]) -> PluginHost {
        PluginHost {
            script: script.to_string(),
            limits: Arc::new(Limits {
                id: "test".into(),
                permissions: Permissions {
                    net_hosts: hosts.iter().map(ToString::to_string).collect(),
                    secrets: ["token".to_string()].into(),
                },
                settings: [("color".to_string(), "blue".to_string())].into(),
                secrets: Arc::new(|key| (key == "token").then(|| "s3cret".to_string())),
                net: NetClient::new(None, false).expect("client"),
            }),
            call_time: Duration::from_millis(1500),
            instance: tokio::sync::Mutex::new(None),
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn functions_exchange_json() {
        let plugin = host(
            "let count = 0;
             export function add(a, b) { count += 1; return { sum: a.n + b, count }; }
             export async function tools() {
               return [xc.crypto.sha256('a'), xc.settings.get('color'), xc.settings.get('x'),
                 xc.crypto.base64Decode(xc.crypto.base64Encode('ä'))];
             }
             export const fail = () => { throw new Error('no luck'); };",
            &[],
        );
        let args = || vec![json!({ "n": 2 }), json!(3)];
        assert_eq!(
            plugin.call("add", args()).await.expect("call"),
            json!({ "sum": 5, "count": 1 })
        );
        assert_eq!(plugin.call("add", args()).await.expect("call")["count"], 2);
        let tools = plugin.call("tools", Vec::new()).await.expect("tools");
        assert_eq!(tools[0].as_str().map(str::len), Some(64));
        assert_eq!((&tools[1], &tools[2], &tools[3]), (&json!("blue"), &Value::Null, &json!("ä")));
        let failed = plugin.call("fail", Vec::new()).await.expect_err("error").to_string();
        assert!(failed.contains("no luck"), "{failed}");
        let missing = plugin.call("search", Vec::new()).await;
        assert!(matches!(missing, Err(PluginError::MissingFunction("search"))));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn there_is_no_way_out_of_the_sandbox() {
        let plugin = host(
            "export function look() {
               return ['process', 'require', 'std', 'os', 'fetch', 'Deno', '__xc', 'host']
                 .filter((name) => typeof globalThis[name] !== 'undefined');
             }
             export async function load() {
               const found = [];
               for (const name of ['std', 'os', 'fs', './other.js', 'file:///etc/passwd']) {
                 try { await import(name); found.push(name); } catch {}
               }
               return found;
             }
             export function tamper() {
               try { xc.http.fetch = () => 1; } catch {}
               try { delete xc.http; } catch {}
               return typeof xc.http.fetch === 'function' && xc.http.fetch.length;
             }
             export async function reach(url) { return (await xc.http.fetch(url)).status; }",
            &["allowed.example.org"],
        );
        assert_eq!(plugin.call("look", Vec::new()).await.expect("look"), json!([]));
        assert_eq!(plugin.call("load", Vec::new()).await.expect("load"), json!([]));
        assert_eq!(plugin.call("tamper", Vec::new()).await.expect("tamper"), json!(1));
        for url in ["https://example.com/", "http://allowed.example.org/", "file:///C:/x", "x"] {
            let error = plugin.call("reach", vec![json!(url)]).await.expect_err(url).to_string();
            assert!(error.contains("may not contact") || error.contains("not a valid"), "{error}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn endless_loops_and_huge_memory_are_stopped() {
        let plugin = host(
            "let calls = 0;
             export function loop() { while (true) {} }
             export function wait() { return new Promise(() => {}); }
             export function eat() { const all = []; while (true) all.push(new Array(1e6).fill(1)); }
             export function deep() { const f = () => f() + 1; return f(); }
             export function ok() { return ++calls; }",
            &[],
        );
        assert_eq!(plugin.call("ok", Vec::new()).await.expect("ok"), json!(1));
        assert!(matches!(plugin.call("loop", Vec::new()).await, Err(PluginError::Timeout)));
        assert!(matches!(plugin.call("wait", Vec::new()).await, Err(PluginError::Timeout)));
        assert!(plugin.call("eat", Vec::new()).await.is_err());
        assert!(plugin.call("deep", Vec::new()).await.is_err());
        // The plugin starts over and works again.
        assert_eq!(plugin.call("ok", Vec::new()).await.expect("ok"), json!(1));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn secrets_stay_out_of_the_program() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/data"))
            .and(header("authorization", "Bearer s3cret"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "ok": true })))
            .mount(&server)
            .await;
        Mock::given(path("/away"))
            .respond_with(
                ResponseTemplate::new(302).insert_header("location", "https://evil.example.org/"),
            )
            .mount(&server)
            .await;
        let plugin = host(
            "export async function send(base) {
               const token = xc.settings.secret('token');
               const answer = await xc.http.fetch(base + '/data', { method: 'POST',
                 headers: { Authorization: `Bearer ${token}` }, body: { a: 1 }, query: { q: 'ä b' } });
               return { token, status: answer.status, body: answer.json() };
             }
             export async function away(base) { return (await xc.http.fetch(base + '/away')).status; }
             export function other() { return xc.settings.secret('other'); }",
            &["127.0.0.1"],
        );
        let answer = plugin.call("send", vec![json!(server.uri())]).await.expect("send");
        assert_eq!(answer["status"], 200);
        assert_eq!(answer["body"]["ok"], true);
        assert!(!answer.to_string().contains("s3cret"));
        assert_eq!(plugin.call("other", Vec::new()).await.expect("other"), Value::Null);
        assert!(plugin.call("away", vec![json!(server.uri())]).await.is_err());
    }
}
