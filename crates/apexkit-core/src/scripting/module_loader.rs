use std::collections::HashMap;
use std::io::{Cursor, Write};
use std::path::Path;
use std::sync::{Arc, OnceLock, RwLock};
use std::time::Duration;

use oxc::{
    CompilerInterface, codegen::CodegenReturn, diagnostics::Diagnostics, span::SourceType,
    transformer::TransformOptions,
};
use regex::Regex;
use rquickjs::loader::{ImportAttributes, Loader, Resolver};
use rquickjs::module::Declared;
use rquickjs::{Ctx, Error as QjsError, Module, Result as QjsResult};
use serde::{Deserialize, Serialize};
use serde_json::json;
use zip::ZipWriter;
use zip::write::FileOptions;

use crate::database::traits::Db;
use crate::models::{CreateTemplateReq, ai::CreateActionReq, script::CreateScriptReq};

struct TypeScriptCompiler {
    transform_options: TransformOptions,
    pub output: String,
    pub errors: Vec<String>,
}

impl Default for TypeScriptCompiler {
    fn default() -> Self {
        Self {
            transform_options: TransformOptions::default(),
            output: String::new(),
            errors: Vec::new(),
        }
    }
}

impl CompilerInterface for TypeScriptCompiler {
    fn transform_options(&self) -> Option<&TransformOptions> {
        Some(&self.transform_options)
    }

    fn after_codegen(&mut self, ret: CodegenReturn<'_>) {
        self.output = ret.code;
    }

    fn handle_errors(&mut self, errors: Diagnostics) {
        for err in errors {
            self.errors.push(err.to_string());
        }
    }
}

/// Transpiles TypeScript / TSX to clean JavaScript using the Oxc transformer.
pub fn transpile_ts(source_text: &str, file_path: &str) -> Result<String, String> {
    let path = Path::new(file_path);

    // [CRITICAL FIX]: Always parse source as TSX.
    // TypeScript is a strict subset of TSX, meaning normal TS works perfectly fine,
    // but now Webhooks and Modules can natively parse React/Hono JSX tags!
    let source_type = SourceType::tsx();

    let mut compiler = TypeScriptCompiler::default();
    compiler.compile(source_text, source_type, path);

    if !compiler.errors.is_empty() {
        return Err(format!(
            "TypeScript Transpilation Error: {:?}",
            compiler.errors
        ));
    }

    Ok(compiler.output)
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct FileMetadata {
    #[serde(default)]
    pub id: Option<i64>,
    pub name: String,
    #[serde(default = "default_extension")]
    pub extension: String,
    #[serde(default)]
    pub target_collection: Option<String>,
    #[serde(default = "default_type")]
    pub r#type: String,
    #[serde(default = "default_path")]
    pub path: String,
    #[serde(default = "default_trigger")]
    pub trigger_type: String,
    #[serde(default = "default_true")]
    pub active: bool,
    #[serde(default = "default_visibility")]
    pub visibility: String,
}

fn default_extension() -> String {
    "js".to_string()
}
fn default_type() -> String {
    "webhook".to_string()
}
fn default_path() -> String {
    "./webhooks/".to_string()
}
fn default_trigger() -> String {
    "manually".to_string()
}
fn default_true() -> bool {
    true
}
fn default_visibility() -> String {
    "private".to_string()
}

#[derive(Clone, Default)]
pub struct VfsState {
    pub files: Arc<RwLock<HashMap<(String, String), String>>>,
}

impl VfsState {
    pub fn new() -> Self {
        Self {
            files: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// Stores a file in VFS, automatically transpiling TypeScript to JS beforehand.
    pub fn set_file(&self, scope: &str, path: &str, content: &str) {
        let executable_js = transpile_ts(content, path).unwrap_or_else(|_| content.to_string());
        self.files
            .write()
            .unwrap()
            .insert((scope.to_string(), path.to_string()), executable_js);
    }

    pub fn get_file(&self, scope: &str, path: &str) -> Option<String> {
        let lock = self.files.read().unwrap();
        if let Some(content) = lock.get(&(scope.to_string(), path.to_string())) {
            return Some(content.clone());
        }
        if scope != "root" {
            if let Some(content) = lock.get(&("root".to_string(), path.to_string())) {
                return Some(content.clone());
            }
        }
        None
    }

    pub fn remove_file(&self, scope: &str, path: &str) {
        self.files
            .write()
            .unwrap()
            .remove(&(scope.to_string(), path.to_string()));
    }
}

pub struct ApexModuleResolver;

/// Bare specifiers a script may import.
///
/// Each one is either an LLRT primitive that holds no host handle, or a shim
/// backed by an existing ApexKit builtin (`$fs`, `$env`, the console).
const VIRTUAL_BUILTINS: &[&str] = &[
    "abort",
    "buffer",
    "console",
    "crypto",
    "events",
    "fs",
    "fs/promises",
    "path",
    "process",
    "stream/web",
    "url",
    "util",
];

/// Node builtins that would hand a script the host. Refused with a clear
/// message instead of a bare "module not found".
const BLOCKED_BUILTINS: &[&str] = &[
    "async_hooks",
    "child_process",
    "cluster",
    "dgram",
    "diagnostics_channel",
    "dns",
    "http",
    "http2",
    "https",
    "inspector",
    "module",
    "net",
    "os",
    "perf_hooks",
    "readline",
    "repl",
    "stream",
    "string_decoder",
    "tls",
    "trace_events",
    "tty",
    "v8",
    "vm",
    "wasi",
    "worker_threads",
    "zlib",
];

fn virtual_builtin(builtin: &str) -> QjsResult<String> {
    if VIRTUAL_BUILTINS.contains(&builtin) {
        return Ok(format!("apex-builtin:{builtin}"));
    }
    if BLOCKED_BUILTINS.contains(&builtin) {
        return Err(QjsError::new_from_js_message(
            "Module",
            "import",
            format!("node:{builtin} is not available inside the ApexKit sandbox"),
        ));
    }
    Err(QjsError::new_from_js_message(
        "Module",
        "import",
        format!("Unknown builtin module 'node:{builtin}'"),
    ))
}

impl Resolver for ApexModuleResolver {
    fn resolve<'js>(
        &mut self,
        _ctx: &Ctx<'js>,
        base: &str,
        name: &str,
        _attr: Option<ImportAttributes<'js>>,
    ) -> QjsResult<String> {
        if name.starts_with("http://") || name.starts_with("https://") {
            return Ok(name.to_string());
        }
        // `node:fs` and `fs` must behave identically.
        if let Some(builtin) = name.strip_prefix("node:") {
            return virtual_builtin(builtin);
        }
        if VIRTUAL_BUILTINS.contains(&name) {
            return Ok(format!("apex-builtin:{name}"));
        }
        if base.starts_with("http://") || base.starts_with("https://") {
            if let Ok(base_url) = url::Url::parse(base) {
                if let Ok(joined) = base_url.join(name) {
                    return Ok(joined.to_string());
                }
            }
        }
        if name.starts_with("@/custom/") {
            let clean = name.strip_prefix("@/custom/").unwrap();
            return Ok(format!(
                "./modules/custom/{}.js",
                clean.trim_end_matches(".js").trim_end_matches(".ts")
            ));
        }
        if name.starts_with("@/esm/") {
            let clean = name.strip_prefix("@/esm/").unwrap();
            return Ok(format!(
                "./modules/esm/{}.js",
                clean.trim_end_matches(".js").trim_end_matches(".ts")
            ));
        }
        if name.starts_with("./") || name.starts_with("../") {
            return Ok(format!("{}{}", base, name));
        }
        Ok(name.to_string())
    }
}

static BLOCKING_HTTP_CLIENT: OnceLock<ureq::Agent> = OnceLock::new();

fn get_ureq_agent() -> &'static ureq::Agent {
    BLOCKING_HTTP_CLIENT.get_or_init(|| {
        ureq::builder()
            .timeout(Duration::from_secs(15))
            .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36")
            .build()
    })
}

static MODULE_CACHE: OnceLock<RwLock<HashMap<String, String>>> = OnceLock::new();
fn get_module_cache() -> &'static RwLock<HashMap<String, String>> {
    MODULE_CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

// 1. Update the Struct to hold the scope string
pub struct ApexModuleLoader {
    pub vfs: VfsState,
    pub db: Arc<dyn Db>,
    pub scope: String, // <--- ADD THIS
}

/// Virtual modules served from JavaScript, all backed by existing builtins.
const FS_PROMISES_MODULE: &str = r#"
const b64ToBytes = (b64) => {
    if (typeof Buffer !== "undefined") return Buffer.from(b64, "base64");
    const bin = atob(b64);
    const out = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
    return out;
};

const fsError = (code, syscall, path) => {
    const err = new Error(`${code}: ${syscall} '${path}'`);
    err.code = code;
    err.path = String(path);
    err.syscall = syscall;
    return err;
};

export async function readFile(path, options) {
    const name = String(path);
    const encoding = typeof options === "string" ? options : options && options.encoding;
    if (!(await $fs.exists(name))) throw fsError("ENOENT", "open", name);
    if (encoding) return await $fs.read(name);
    return b64ToBytes(await $fs.readBytes(name));
}

export async function writeFile(path, data) {
    const name = String(path);
    if (typeof data === "string") return void (await $fs.write(name, data));
    if (data instanceof ArrayBuffer || ArrayBuffer.isView(data)) {
        return void (await $fs.writeBytes(name, data));
    }
    return void (await $fs.write(name, String(data)));
}

export async function appendFile(path, data) {
    const name = String(path);
    let previous = "";
    if (await $fs.exists(name)) previous = await $fs.read(name);
    const addition = typeof data === "string" ? data : String(data);
    return void (await $fs.write(name, previous + addition));
}

export async function readdir(path, options) {
    const entries = await $fs.list(String(path));
    if (options && options.withFileTypes) {
        return entries.map((entry) => ({
            name: entry.name,
            isFile: () => !entry.isDir,
            isDirectory: () => entry.isDir,
        }));
    }
    return entries.map((entry) => entry.name);
}

export async function mkdir(path) { return void (await $fs.mkdir(String(path))); }
export async function rm(path) { return void (await $fs.delete(String(path))); }
export async function rmdir(path) { return void (await $fs.delete(String(path))); }
export async function unlink(path) { return void (await $fs.delete(String(path))); }

export async function stat(path) {
    const info = await $fs.stat(String(path));
    return {
        size: info.size,
        isFile: () => !info.isDir,
        isDirectory: () => info.isDir,
        mtimeMs: (info.modified || 0) * 1000,
        birthtimeMs: (info.created || 0) * 1000,
        mtime: new Date((info.modified || 0) * 1000),
    };
}

export async function lstat(path) { return await stat(path); }

export async function access(path) {
    const name = String(path);
    if (!(await $fs.exists(name))) throw fsError("ENOENT", "access", name);
}

export async function copyFile(source, destination) {
    const bytes = b64ToBytes(await $fs.readBytes(String(source)));
    return void (await $fs.writeBytes(String(destination), bytes));
}

export async function rename(from, to) {
    const bytes = b64ToBytes(await $fs.readBytes(String(from)));
    await $fs.writeBytes(String(to), bytes);
    await $fs.delete(String(from));
}

export async function mkdtemp(prefix) {
    const dir = String(prefix) + Math.random().toString(36).slice(2, 10);
    await $fs.mkdir(dir);
    return dir;
}

export const constants = Object.freeze({ F_OK: 0, R_OK: 4, W_OK: 2, X_OK: 1 });

export default {
    readFile, writeFile, appendFile, readdir, mkdir, rm, rmdir, unlink,
    stat, lstat, access, copyFile, rename, mkdtemp, constants
};
"#;

const FS_MODULE: &str = r#"
import * as promises from "node:fs/promises";

export { promises };
export const constants = promises.constants;

const asyncOnly = (name) => () => {
    throw new Error(
        `fs.${name} is not available: ApexKit's sandboxed filesystem is async-only. ` +
        `Use fs.promises.${name.replace(/Sync$/, "")}() or $fs instead.`
    );
};

export const readFileSync = asyncOnly("readFileSync");
export const writeFileSync = asyncOnly("writeFileSync");
export const appendFileSync = asyncOnly("appendFileSync");
export const readdirSync = asyncOnly("readdirSync");
export const mkdirSync = asyncOnly("mkdirSync");
export const rmSync = asyncOnly("rmSync");
export const unlinkSync = asyncOnly("unlinkSync");
export const statSync = asyncOnly("statSync");
export const existsSync = asyncOnly("existsSync");

export default {
    ...promises,
    promises,
    constants,
    readFileSync, writeFileSync, appendFileSync, readdirSync,
    mkdirSync, rmSync, unlinkSync, statSync, existsSync
};
"#;

const PROCESS_MODULE: &str = r#"
const p = globalThis.process;

export const env = p.env;
export const version = p.version;
export const versions = p.versions;
export const platform = p.platform;
export const arch = p.arch;
export const pid = p.pid;
export const argv = p.argv;
export const cwd = p.cwd;
export const nextTick = p.nextTick;
export const hrtime = p.hrtime;
export const uptime = p.uptime;
export const memoryUsage = p.memoryUsage;
export const exit = p.exit;
export const stdout = p.stdout;
export const stderr = p.stderr;
export const on = p.on;
export const once = p.once;
export const off = p.off;
export const emit = p.emit;

export default p;
"#;

const CONSOLE_MODULE: &str = r#"
const call = (method) => (...args) => {
    const target = globalThis.console && globalThis.console[method]
        ? globalThis.console[method]
        : globalThis.console.log;
    return target.apply(globalThis.console, args);
};

export const log = call("log");
export const info = call("info");
export const warn = call("warn");
export const error = call("error");
export const debug = call("debug");
export const trace = call("trace");
export const dir = call("dir");
export const table = call("table");
export const assert = call("assert");
export const group = call("group");
export const groupEnd = call("groupEnd");
export const time = call("time");
export const timeEnd = call("timeEnd");

export default globalThis.console;
"#;

const ABORT_MODULE: &str = r#"
export const AbortController = globalThis.AbortController;
export const AbortSignal = globalThis.AbortSignal;

export default { AbortController, AbortSignal };
"#;

fn load_virtual_builtin<'js>(
    ctx: &Ctx<'js>,
    name: &str,
    builtin: &str,
) -> QjsResult<Module<'js, Declared>> {
    match builtin {
        "buffer" => Module::declare_def::<llrt_buffer::BufferModule, _>(ctx.clone(), name),
        "crypto" => Module::declare_def::<llrt_crypto::CryptoModule, _>(ctx.clone(), name),
        "events" => Module::declare_def::<llrt_events::EventsModule, _>(ctx.clone(), name),
        "path" => Module::declare_def::<llrt_path::PathModule, _>(ctx.clone(), name),
        "url" => Module::declare_def::<llrt_url::UrlModule, _>(ctx.clone(), name),
        "util" => Module::declare_def::<llrt_util::UtilModule, _>(ctx.clone(), name),
        "stream/web" => {
            Module::declare_def::<llrt_stream_web::StreamWebModule, _>(ctx.clone(), name)
        }
        "fs/promises" => Module::declare(ctx.clone(), name, FS_PROMISES_MODULE),
        "fs" => Module::declare(ctx.clone(), name, FS_MODULE),
        "process" => Module::declare(ctx.clone(), name, PROCESS_MODULE),
        "console" => Module::declare(ctx.clone(), name, CONSOLE_MODULE),
        "abort" => Module::declare(ctx.clone(), name, ABORT_MODULE),
        other => Err(QjsError::new_from_js_message(
            "Module",
            "import",
            format!("Unknown builtin module '{other}'"),
        )),
    }
}

impl Loader for ApexModuleLoader {
    fn load<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        name: &str,
        _attr: Option<ImportAttributes<'js>>,
    ) -> QjsResult<Module<'js, Declared>> {
        let name_str = name.to_string();

        if let Some(builtin) = name_str.strip_prefix("apex-builtin:") {
            return load_virtual_builtin(ctx, name, builtin);
        }

        if name_str.ends_with(".wasm") {
            let js_code = format!("export default \"{}\";", name_str);
            return Module::declare(ctx.clone(), name, js_code);
        }

        let raw_code = if name.starts_with("http://") || name.starts_with("https://") {
            super::builtins::http::guard_remote_url(name, self.scope == "root")
                .map_err(|e| QjsError::new_from_js_message("Module", "import", e))?;

            if let Some(cached) = get_module_cache().read().unwrap().get(name) {
                cached.clone()
            } else {
                let res = get_ureq_agent()
                    .get(name)
                    .call()
                    .map_err(|_| QjsError::Unknown)?;

                let downloaded = res.into_string().map_err(|_| QjsError::Unknown)?;

                get_module_cache()
                    .write()
                    .unwrap()
                    .insert(name_str.clone(), downloaded.clone());
                downloaded
            }
        // 2. Use the dynamic scope string here instead of hardcoded "root"
        } else if let Some(content) = self.vfs.get_file(&self.scope, name) {
            content
        } else if name.starts_with("./modules/") {
            let script_name = name
                .split('/')
                .last()
                .unwrap()
                .trim_end_matches(".js")
                .trim_end_matches(".ts")
                .to_string();

            // 3. This will now correctly be the Scoped DB (Tenant/Sandbox)
            let db = self.db.clone();

            let code_res = std::thread::spawn(move || {
                futures::executor::block_on(async { db.get_script_by_name(&script_name).await })
            })
            .join()
            .unwrap_or(Ok(None));

            if let Ok(Some(script)) = code_res {
                script.code
            } else {
                return Err(QjsError::Unknown);
            }
        } else if std::path::Path::new(name).exists() {
            std::fs::read_to_string(name).map_err(|_| QjsError::Unknown)?
        } else {
            return Err(QjsError::Unknown);
        };

        let executable_code = transpile_ts(&raw_code, name).unwrap_or(raw_code);

        Module::declare(ctx.clone(), name, executable_code)
    }
}

pub struct WorkspaceManager;

impl WorkspaceManager {
    pub async fn export_workspace_zip(db: &Arc<dyn Db>, scope_id: &str) -> Result<Vec<u8>, String> {
        let mut buffer = Cursor::new(Vec::new());

        {
            let mut zip = ZipWriter::new(&mut buffer);
            let options = FileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated)
                .unix_permissions(0o755);

            let pkg_json = json!({
                "name": "apexkit-workspace",
                "type": "module",
                "scope": scope_id,
                "__track__": false,
                "dependencies": {}
            });
            zip.start_file("package.json", options)
                .map_err(|e| e.to_string())?;
            zip.write_all(serde_json::to_string_pretty(&pkg_json).unwrap().as_bytes())
                .map_err(|e| e.to_string())?;

            if let Ok(scripts) = db.list_scripts().await {
                for script in scripts {
                    let mut meta = FileMetadata {
                        id: Some(script.id),
                        name: script.name.clone(),
                        extension: "js".to_string(),
                        target_collection: script.target_collection.clone(),
                        r#type: "webhook".to_string(),
                        path: "./webhooks/".to_string(),
                        trigger_type: script.trigger_type.clone(),
                        active: script.active,
                        visibility: script.visibility.clone(),
                    };

                    if let Some(db_meta) = &script.metadata {
                        if let Ok(parsed) = serde_json::from_value::<FileMetadata>(db_meta.clone())
                        {
                            meta.r#type = parsed.r#type;
                            meta.path = parsed.path;
                            meta.extension = parsed.extension;
                        }
                    }

                    let meta_js = format!(
                        "export const __fileMetadata__ = {};\n\n{}",
                        serde_json::to_string_pretty(&meta).unwrap(),
                        script.code
                    );
                    let filename = format!(
                        "{}{}.{}",
                        meta.path.trim_start_matches("./"),
                        meta.name,
                        meta.extension
                    );

                    zip.start_file(&filename, options)
                        .map_err(|e| e.to_string())?;
                    zip.write_all(meta_js.as_bytes())
                        .map_err(|e| e.to_string())?;
                }
            }

            zip.finish().map_err(|e| e.to_string())?;
        }
        Ok(buffer.into_inner())
    }

    pub async fn commit_file_to_db(
        db: &Arc<dyn Db>,
        path: &str,
        content: &str,
    ) -> Result<String, String> {
        let clean_path = path.replace('\\', "/");
        let filename = Path::new(&clean_path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("");

        // 0. Ignore system/hidden files like .gitkeep
        if filename.starts_with('.') || filename.ends_with(".gitkeep") {
            return Ok("Ignored hidden/system file".to_string());
        }

        // 1. Check for AI Actions (.json or ai_actions/)
        if clean_path.starts_with("ai_actions/") || clean_path.ends_with(".json") {
            let json_str = content.trim();
            if let Ok(payload) = serde_json::from_str::<serde_json::Value>(json_str) {
                let action_val = payload.get("action").cloned().unwrap_or(payload);
                if let Ok(action_req) =
                    serde_json::from_value::<CreateActionReq>(action_val.clone())
                {
                    let name = action_req.name.clone();
                    db.create_ai_action(action_req)
                        .await
                        .map_err(|e| e.to_string())?;
                    return Ok(format!("AI Action '{}' committed to DB", name));
                } else if let Some(obj) = action_val.as_object() {
                    let slug = obj
                        .get("slug")
                        .and_then(|v| v.as_str())
                        .map(String::from)
                        .unwrap_or_else(|| {
                            Path::new(&clean_path)
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .unwrap_or("action")
                                .to_string()
                        });
                    let name = obj
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or(&slug)
                        .to_string();
                    let model = obj
                        .get("model")
                        .and_then(|v| v.as_str())
                        .unwrap_or("gemini-2.5-flash")
                        .to_string();
                    let template = obj
                        .get("template")
                        .and_then(|v| v.as_str())
                        .unwrap_or("{{prompt}}")
                        .to_string();
                    let system_prompt = obj
                        .get("system_prompt")
                        .and_then(|v| v.as_str())
                        .map(String::from);
                    let config = obj.get("config").cloned();

                    let action_req = CreateActionReq {
                        slug: slug.clone(),
                        name: name.clone(),
                        model,
                        system_prompt,
                        template,
                        config,
                    };
                    db.create_ai_action(action_req)
                        .await
                        .map_err(|e| e.to_string())?;
                    return Ok(format!("AI Action '{}' committed to DB", name));
                }
            }
            return Err("Invalid AI action JSON format".to_string());
        }

        // 2. Check for Templates (.html or templates/)
        if clean_path.starts_with("templates/") || clean_path.ends_with(".html") {
            let html_meta_re =
                Regex::new(r"(?s)<!--\s*__fileMetadata__\s*=\s*(\{.*?\})\s*-->").unwrap();
            let mut slug = Path::new(&clean_path)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("template")
                .to_string();

            let mut clean_html = content.trim().to_string();

            if let Some(caps) = html_meta_re.captures(content) {
                if let Some(meta_str) = caps.get(1) {
                    if let Ok(meta) = serde_json::from_str::<FileMetadata>(meta_str.as_str()) {
                        if !meta.name.is_empty() {
                            slug = meta.name;
                        }
                    }
                }
                clean_html = html_meta_re.replace(content, "").trim().to_string();
            }

            db.create_template(CreateTemplateReq {
                slug: slug.clone(),
                content: clean_html,
                script_id: None,
            })
            .await
            .map_err(|e| e.to_string())?;
            return Ok(format!("Template '{}' committed to DB", slug));
        }

        // 3. Check for Scripts / Webhooks / Custom Modules with JS export metadata
        let js_meta_re = Regex::new(
            r"(?s)(?:\/\*\*.*?\*\/\s*)?export\s+const\s+__fileMetadata__\s*=\s*(\{.*?\});?",
        )
        .unwrap();

        if let Some(caps) = js_meta_re.captures(content) {
            let meta_json = caps.get(1).unwrap().as_str();
            let meta: FileMetadata = serde_json::from_str(meta_json)
                .map_err(|e| format!("Invalid __fileMetadata__: {}", e))?;

            let clean_code = js_meta_re.replace(content, "").trim().to_string();
            let meta_val = serde_json::to_value(&meta).ok();

            db.create_script(CreateScriptReq {
                name: meta.name.clone(),
                trigger_type: meta.trigger_type,
                target_collection: meta.target_collection,
                code: clean_code,
                active: meta.active,
                visibility: meta.visibility,
                metadata: meta_val,
            })
            .await
            .map_err(|e| e.to_string())?;
            return Ok(format!("Script/Module '{}' committed to DB", meta.name));
        }

        // Fallback for raw scripts without metadata header
        let default_name = Path::new(&clean_path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("script")
            .to_string();

        db.create_script(CreateScriptReq {
            name: default_name.clone(),
            trigger_type: "manual".to_string(),
            target_collection: None,
            code: content.trim().to_string(),
            active: true,
            visibility: "private".to_string(),
            metadata: None,
        })
        .await
        .map_err(|e| e.to_string())?;

        Ok(format!("Script/Module '{}' committed to DB", default_name))
    }
}
