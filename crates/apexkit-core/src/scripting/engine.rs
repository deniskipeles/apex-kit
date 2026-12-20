use crate::realtime::EventScope;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use regex::Regex;
use serde_json::{Value as JsonValue, json};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock};
use tokio::sync::Semaphore;

use rquickjs::{AsyncContext, AsyncRuntime, CatchResultExt, Function, Object, Promise};
use rquickjs_serde::{from_value, to_value};

use super::builtins::{
    register_ai, register_cache, register_cmd, register_console, register_db, register_env,
    register_fetch, register_file_tools, register_fs, register_http, register_mail, register_queue,
    register_realtime, register_root, register_util, register_wasm, register_zip,
};
use super::context::ScriptContext;
use super::module_loader::transpile_ts;

static SCOPED_SEMAPHORES: OnceLock<RwLock<HashMap<String, Arc<Semaphore>>>> = OnceLock::new();

fn get_scoped_semaphore(scope_str: &str) -> Arc<Semaphore> {
    let limit = std::env::var("SCOPE_EXECUTION_LIMIT")
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(50);

    let map = SCOPED_SEMAPHORES.get_or_init(|| RwLock::new(HashMap::new()));

    // Fast path: Read lock
    if let Some(sem) = map.read().unwrap().get(scope_str) {
        return sem.clone();
    }

    // Slow path: Write lock to insert new scope
    let mut write_map = map.write().unwrap();
    if let Some(sem) = write_map.get(scope_str) {
        return sem.clone();
    }

    let new_sem = Arc::new(Semaphore::new(limit));
    write_map.insert(scope_str.to_string(), new_sem.clone());
    new_sem
}

struct SendWrapper<F>(F);
unsafe impl<F> Send for SendWrapper<F> {}

impl<F: std::future::Future> std::future::Future for SendWrapper<F> {
    type Output = F::Output;
    fn poll(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        let inner = unsafe { self.map_unchecked_mut(|s| &mut s.0) };
        inner.poll(cx)
    }
}

const JS_PRELUDE: &str = r#"
    class Headers {
        constructor(init = {}) {
            this.map = new Map();
            this.raw = {};
            if (init instanceof Headers) {
                init.map.forEach((v, k) => { this.map.set(k, v); this.raw[k] = v; });
            } else if (Array.isArray(init)) {
                init.forEach(([k, v]) => { 
                    const lk = String(k).toLowerCase(); 
                    this.map.set(lk, String(v)); 
                    this.raw[lk] = String(v); 
                });
            } else if (init && typeof init === 'object') {
                Object.entries(init).forEach(([k, v]) => { 
                    const lk = String(k).toLowerCase(); 
                    this.map.set(lk, String(v)); 
                    this.raw[lk] = String(v); 
                });
            }
        }
        get(name) { return this.map.get(String(name).toLowerCase()) || null; }
        set(name, value) { 
            const lk = String(name).toLowerCase(); 
            this.map.set(lk, String(value)); 
            this.raw[lk] = String(value); 
        }
        has(name) { return this.map.has(String(name).toLowerCase()); }
        delete(name) { 
            const lk = String(name).toLowerCase(); 
            this.map.delete(lk); 
            delete this.raw[lk]; 
        }
        forEach(callback) { this.map.forEach((v, k) => callback(v, k, this)); }
    }

    class URLSearchParams {
        constructor(init = "") {
            this.map = new Map();
            if (init instanceof URLSearchParams) {
                init.forEach((v, k) => this.append(k, v));
            } else if (Array.isArray(init)) {
                init.forEach(([k, v]) => this.append(k, v));
            } else if (typeof init === "string") {
                let raw = init.startsWith("?") ? init.slice(1) : init;
                if (raw) {
                    raw.split("&").forEach(pair => {
                        if (!pair) return;
                        const [k, v] = pair.split("=");
                        if (k) this.append(decodeURIComponent(k), decodeURIComponent(v || ""));
                    });
                }
            } else if (init && typeof init === "object") {
                Object.entries(init).forEach(([k, v]) => this.append(k, v));
            }
        }
        get(name) {
            const list = this.map.get(String(name));
            return list && list.length > 0 ? list[0] : null;
        }
        getAll(name) {
            return this.map.get(String(name)) || [];
        }
        has(name) {
            return this.map.has(String(name));
        }
        set(name, value) {
            this.map.set(String(name), [String(value)]);
        }
        append(name, value) {
            const k = String(name);
            if (this.map.has(k)) {
                this.map.get(k).push(String(value));
            } else {
                this.map.set(k, [String(value)]);
            }
        }
        delete(name) {
            this.map.delete(String(name));
        }
        *entries() {
            for (const [k, list] of this.map.entries()) {
                for (const v of list) {
                    yield [k, v];
                }
            }
        }
        *keys() {
            for (const [k, list] of this.map.entries()) {
                for (let i = 0; i < list.length; i++) {
                    yield k;
                }
            }
        }
        *values() {
            for (const list of this.map.values()) {
                for (const v of list) {
                    yield v;
                }
            }
        }
        forEach(callback) {
            for (const [k, v] of this.entries()) {
                callback(v, k, this);
            }
        }
        [Symbol.iterator]() {
            return this.entries();
        }
        toString() {
            const pairs = [];
            for (const [k, v] of this.entries()) {
                pairs.push(encodeURIComponent(k) + "=" + encodeURIComponent(v));
            }
            return pairs.join("&");
        }
    }

    class Response {
        constructor(body, init = {}) {
            this.body = body;
            this.status = init.status || 200;
            this.statusText = init.statusText || "OK";
            this.headers = new Headers(init.headers || {});
            this._headers_raw = this.headers.raw;
            this.ok = this.status >= 200 && this.status < 300;
            this.url = init.url || "";
            this._body_b64 = init._body_b64 || null;

            if (this.body instanceof ArrayBuffer) {
                if (globalThis.$util && globalThis.$util.base64EncodeBuffer) {
                    this._body_b64 = globalThis.$util.base64EncodeBuffer(this.body);
                }
            } else if (ArrayBuffer.isView(this.body)) {
                if (globalThis.$util && globalThis.$util.base64Encode) {
                    this._body_b64 = globalThis.$util.base64Encode(this.body);
                }
            }

            this.text = async () => {
                let out;
                if (typeof this.body === 'string') {
                    out = this.body;
                } else if (this.body && (typeof this.body.arrayBuffer === 'function' || typeof this.body.getReader === 'function')) {
                    out = globalThis.$util.textDecode(await this.arrayBuffer());
                } else {
                    out = JSON.stringify(this.body);
                }
                // Origins sometimes prefix JSON with a UTF-8 BOM; JSON.parse rejects it.
                return out.charCodeAt(0) === 0xFEFF ? out.slice(1) : out;
            };

            this.json = async () => {
                const plain = typeof this.body === 'object' && this.body !== null
                    && typeof this.body.arrayBuffer !== 'function'
                    && typeof this.body.getReader !== 'function';
                if (plain) return this.body;
                let raw = await this.text();
                if (raw.charCodeAt(0) === 0xFEFF) raw = raw.slice(1);
                return JSON.parse(raw);
            };

            this.arrayBuffer = async () => {
                if (this.body && typeof this.body.arrayBuffer === 'function') {
                    return await this.body.arrayBuffer();
                }
                if (this.body && typeof this.body.getReader === 'function') {
                    const reader = this.body.getReader();
                    const chunks = [];
                    let total = 0;
                    for (;;) {
                        const step = await reader.read();
                        if (step.done) break;
                        const u8 = step.value instanceof Uint8Array ? step.value : new Uint8Array(step.value);
                        chunks.push(u8);
                        total += u8.length;
                    }
                    const joined = new Uint8Array(total);
                    let offset = 0;
                    for (const c of chunks) { joined.set(c, offset); offset += c.length; }
                    return joined.buffer;
                }
                if (this._body_b64 && globalThis.$util && globalThis.$util.base64DecodeBuffer) {
                    try {
                        return globalThis.$util.base64DecodeBuffer(this._body_b64);
                    } catch (e) {
                        let bin = globalThis.$util.base64Decode(this._body_b64);
                        let buf = new Uint8Array(bin.length);
                        for (let i = 0; i < bin.length; i++) buf[i] = bin.charCodeAt(i);
                        return buf.buffer;
                    }
                }
                
                if (this.body instanceof ArrayBuffer) return this.body;
                if (ArrayBuffer.isView(this.body)) {
                    return this.body.buffer.slice(this.body.byteOffset, this.body.byteOffset + this.body.byteLength);
                }

                let txt = await this.text();
                let encoder = new TextEncoder();
                return encoder.encode(txt).buffer;
            };
        }
    }

    class URL {
        constructor(urlStr, baseStr) {
            let full = String(urlStr || "");
            if (baseStr && !full.includes('://')) {
                let baseClean = String(baseStr).replace(/\/$/, '');
                full = baseClean + '/' + full.replace(/^\//, '');
            }
            
            this.href = full;
            
            let match = full.match(/^(https?:)\/\/([^\/?#]+)([^?#]*)(?:\?([^#]*))?(?:#(.*))?$/i);
            if (match) {
                this.protocol = match[1].toLowerCase();
                this.host = match[2];
                let hostParts = this.host.split(':');
                this.hostname = hostParts[0];
                this.port = hostParts[1] || "";
                this.origin = this.protocol + "//" + this.host;
                this.pathname = match[3] || "/";
                this.search = match[4] ? "?" + match[4] : "";
                this.hash = match[5] ? '#' + match[5] : "";
            } else {
                this.protocol = "http:";
                this.host = "localhost";
                this.hostname = "localhost";
                this.port = "";
                this.origin = "http://localhost";
                let parts = full.split('#');
                this.hash = parts[1] ? '#' + parts[1] : "";
                let pathAndSearch = parts[0].split('?');
                this.pathname = pathAndSearch[0] || "/";
                this.search = pathAndSearch[1] ? "?" + pathAndSearch[1] : "";
            }

            this.searchParams = new URLSearchParams(this.search);
        }

        toString() {
            return this.origin + this.pathname + (this.searchParams.toString() ? '?' + this.searchParams.toString() : this.search) + this.hash;
        }
    }

    class Request {
        constructor(input, init = {}) {
            if (typeof input === 'object' && input !== null && input.url) {
                this.url = String(input.url);
                this.method = String(init.method || input.method || "GET").toUpperCase();
                this.bodyData = init.body !== undefined ? init.body : (input.bodyData !== undefined ? input.bodyData : null);
                this.headers = new Headers(init.headers || input.headers || {});
            } else {
                this.url = String(input || "");
                this.method = String(init.method || "GET").toUpperCase();
                this.bodyData = init.body !== undefined ? init.body : null;
                this.headers = new Headers(init.headers || {});
            }
            this.args = this.bodyData || {};

            try {
                let u = new URL(this.url);
                let pathRegex = /^(\/(?:tenant|sandbox)\/[^\/]+)?(?:\/api\/v1)?\/(?:run|webhook)\/[^\/]+/;
                let cleanPath = u.pathname.replace(pathRegex, "") || "/";
                this.url = u.origin + cleanPath + u.search + u.hash;
            } catch (e) {}

            this.auth = null;
            const authHeader = this.headers.get("authorization");
            if (authHeader && authHeader.startsWith("Bearer ")) {
                try {
                    const token = authHeader.split(" ")[1];
                    const payload = token.split(".")[1];
                    let b64 = payload.replace(/-/g, '+').replace(/_/g, '/');
                    while (b64.length % 4) b64 += '=';
                    
                    const decoded = JSON.parse(globalThis.$util ? globalThis.$util.base64Decode(b64) : atob(b64));
                    this.auth = {
                        id: decoded.uid,
                        email: decoded.sub,
                        role: decoded.role,
                        scope: decoded.scope
                    };
                } catch (e) {}
            }
        }

        async json() {
            if (this.bodyData === null || this.bodyData === undefined) return {};
            if (typeof this.bodyData === 'string') {
                try { return JSON.parse(this.bodyData); } catch (e) { return {}; }
            }
            return this.bodyData;
        }

        async text() {
            if (this.bodyData === null || this.bodyData === undefined) return "";
            if (typeof this.bodyData === 'string') return this.bodyData;
            return JSON.stringify(this.bodyData);
        }

        async arrayBuffer() {
            const txt = await this.text();
            const encoder = new TextEncoder();
            return encoder.encode(txt).buffer;
        }

        clone() {
            return new Request(this.url, {
                method: this.method,
                headers: this.headers,
                body: this.bodyData
            });
        }
    }

    class WebAssemblyMemory {
        constructor(buffer) {
            this.buffer = buffer;
        }
    }

    class WebAssemblyInstance {
        constructor(exports) {
            this.exports = exports;
        }
    }

    class WebAssemblyModule {
        constructor(b64) {
            this.b64 = b64;
        }
    }

    globalThis.btoa = function(str) { return globalThis.$util.base64Encode(str); };
    globalThis.atob = function(b64) { return globalThis.$util.base64Decode(b64); };

    class TextEncoder {
        constructor(encoding = 'utf-8') { this.encoding = encoding; }
        encode(str = "") {
            const ab = globalThis.$util.textEncode(String(str));
            return new Uint8Array(ab);
        }
        encodeInto(str, uint8Array) {
            const encoded = this.encode(str);
            const len = Math.min(encoded.length, uint8Array.length);
            uint8Array.set(encoded.subarray(0, len));
            return { read: len, written: len };
        }
    }

    class TextDecoder {
        constructor(encoding = 'utf-8', options = {}) {
            this.encoding = encoding;
            this.fatal = options.fatal || false;
            this.ignoreBOM = options.ignoreBOM || false;
        }
        decode(bufferSource, options = {}) {
            if (!bufferSource) return "";
            return globalThis.$util.textDecode(bufferSource);
        }
    }

    globalThis.TextEncoder = TextEncoder;
    globalThis.TextDecoder = TextDecoder;

    // Hono compatibility requirements: Blob and ReadableStream (Dummy implementations to pass checks)
    class Blob {
        constructor(sources = [], options = {}) {
            this.type = options.type || "";
            this.size = 0;
            this.__sources = sources;
        }
        async arrayBuffer() { return new ArrayBuffer(0); }
        async text() { return ""; }
    }
    class ReadableStream {
        constructor(underlyingSource = {}) { this.locked = false; }
        getReader() { return { read: async () => ({ done: true, value: undefined }), releaseLock: () => {} }; }
        cancel() { return Promise.resolve(); }
    }
    
    globalThis.Blob = Blob;
    globalThis.ReadableStream = ReadableStream;

    globalThis.crypto = {
        randomUUID: function() { return globalThis.$util.uuid(); },
        getRandomValues: function(typedArray) {
            if (!typedArray || !typedArray.byteLength) return typedArray;
            const hex = globalThis.$util.randomHex(typedArray.byteLength);
            const view = new Uint8Array(typedArray.buffer, typedArray.byteOffset, typedArray.byteLength);
            for (let i = 0; i < view.length; i++) {
                view[i] = parseInt(hex.substring(i * 2, i * 2 + 2), 16);
            }
            return typedArray;
        },
        subtle: {
            // Required for Hono ETags and Generic Hashing
            async digest(algorithm, data) {
                const alg = typeof algorithm === 'string' ? algorithm : algorithm.name;
                const hex = globalThis.$util.hash(data, alg);
                return globalThis.$util.hexDecode(hex);
            },
            // Required for Hono JWT and Cookie Signing
            async importKey(format, keyData, algo, extractable, usages) {
                return { type: "secret", extractable, algorithm: algo, usages, __keyData: keyData };
            },
            async sign(algorithm, key, data) {
                const algName = typeof algorithm === 'string' ? algorithm : algorithm.name;
                if (algName === "HMAC") {
                    const hex = globalThis.$util.hmac(data, key.__keyData);
                    return globalThis.$util.hexDecode(hex);
                }
                throw new Error("Unsupported signature algorithm: " + algName);
            },
            async verify(algorithm, key, signature, data) {
                const algName = typeof algorithm === 'string' ? algorithm : algorithm.name;
                if (algName === "HMAC") {
                    const expectedHex = globalThis.$util.hmac(data, key.__keyData);
                    const providedHex = globalThis.$util.hexEncode(signature);
                    return expectedHex === providedHex;
                }
                throw new Error("Unsupported verification algorithm: " + algName);
            }
        }
    };

    globalThis.setTimeout = function(callback, ms) {
        let id = globalThis.$util.randomHex(8);
        if (!globalThis.__timeouts) globalThis.__timeouts = {};
        globalThis.__timeouts[id] = false; 

        globalThis.$util.sleep(ms).then(() => {
            if (!globalThis.__timeouts[id]) {
                callback();
                delete globalThis.__timeouts[id];
            }
        });
        return id;
    };

    globalThis.clearTimeout = function(id) {
        if (globalThis.__timeouts) globalThis.__timeouts[id] = true;
    };

    globalThis.setInterval = function(callback, ms) {
        const period = Math.max(0, Number(ms) || 0);
        const id = "iv-" + globalThis.$util.randomHex(8);
        if (!globalThis.__intervals) globalThis.__intervals = {};
        const state = { stopped: false };
        globalThis.__intervals[id] = state;

        const tick = () => {
            globalThis.$util.sleep(period).then(() => {
                if (state.stopped) return;
                try {
                    callback();
                } catch (err) {
                    if (globalThis.console && globalThis.console.error) globalThis.console.error(err);
                }
                tick();
            });
        };
        tick();
        return id;
    };

    globalThis.clearInterval = function(id) {
        const state = globalThis.__intervals && globalThis.__intervals[id];
        if (!state) return;
        state.stopped = true;
        delete globalThis.__intervals[id];
    };

    globalThis.setImmediate = function(callback) {
        const args = Array.prototype.slice.call(arguments, 1);
        return globalThis.setTimeout(() => callback.apply(null, args), 0);
    };

    globalThis.queueMicrotask = function(callback) {
        Promise.resolve().then(callback);
    };

    globalThis.WebAssembly = {
        Memory: WebAssemblyMemory,
        Instance: WebAssemblyInstance,
        Module: WebAssemblyModule,

        _toBase64: async function(bufferSource) {
            if (typeof bufferSource === 'string') return bufferSource;
            if (bufferSource instanceof WebAssemblyModule) return bufferSource.b64;

            let ab;
            if (bufferSource instanceof ArrayBuffer) {
                ab = bufferSource;
            } else if (ArrayBuffer.isView(bufferSource)) {
                ab = bufferSource.buffer.slice(bufferSource.byteOffset, bufferSource.byteOffset + bufferSource.byteLength);
            } else if (bufferSource && typeof bufferSource.arrayBuffer === 'function') {
                ab = await bufferSource.arrayBuffer();
            } else {
                return String(bufferSource);
            }

            if (globalThis.$util && globalThis.$util.base64EncodeBuffer) {
                return globalThis.$util.base64EncodeBuffer(ab);
            }

            const uint8 = new Uint8Array(ab);
            let binary = '';
            const chunkSize = 8192;
            for (let i = 0; i < uint8.length; i += chunkSize) {
                binary += String.fromCharCode.apply(null, uint8.subarray(i, i + chunkSize));
            }
            return btoa(binary);
        },

        async instantiate(bufferSource, importObject = {}) {
            let b64 = await this._toBase64(bufferSource);
            const res = await $wasm.__instantiate(b64, importObject);
            
            const module = new WebAssemblyModule(b64);
            const instance = new WebAssemblyInstance(res.exports);
            
            if (bufferSource instanceof WebAssemblyModule) {
                return instance;
            }
            return { module, instance };
        },

        async instantiateStreaming(source, importObject = {}) {
            const response = await source;
            const ab = await response.arrayBuffer();
            return await this.instantiate(ab, importObject);
        },

        async compile(bufferSource) {
            let b64 = await this._toBase64(bufferSource);
            return new WebAssemblyModule(b64);
        }
    };

    class ApexKit {
        constructor(contextId = null) { 
            this.contextId = contextId;
            this.dbRef = this.contextId ? globalThis.$root?.db : globalThis.$db;
            
            if (this.contextId && !this.dbRef) {
                throw new Error("Access Denied: Root scope required for context switching.");
            }
        }
        
        tenant(id) { return new ApexKit("tenant:" + id); }
        sandbox(id) { return new ApexKit("sandbox:" + id); }

        _call(method, ...args) {
             if (this.contextId) {
                 return method(this.contextId, ...args);
             } else {
                 return method(...args);
             }
        }

        collection(name) {
            const self = this;
            const rec = this.dbRef.records;
            return {
                list: async (opts) => self._call(rec.list, name, opts),
                get: async (id, opts) => self._call(rec.get, name, id, opts?.expand),
                create: async (data) => self._call(rec.create, name, data),
                update: async (id, data) => self._call(rec.update, name, id, data),
                delete: async (id) => self._call(rec.delete, name, id),
                searchVector: async (f, v, l) => self._call(rec.searchVector, name, f, v, l),
                getVector: async (id) => self._call(rec.getVector, name, id)
            };
        }
        
        async query(queryObject) {
            return this._call(this.dbRef.query, queryObject);
        }
        
        get users() {
            const self = this;
            const u = this.dbRef.users;
            return {
                create: async (e, p, r) => self._call(u.create, e, p, r),
                get: async (e) => self._call(u.get, e)
            }
        }
        
        get collections() {
            const self = this;
            const c = this.dbRef.collections;
            return {
                list: async () => self._call(c.list)
            }
        }

        get files() {
            const self = this;
            const f = this.dbRef.files;
            return {
                list: async (l, o) => self._call(f.list, l, o)
            }
        }
    }
    
    globalThis.URL = URL;
    globalThis.URLSearchParams = URLSearchParams;
    globalThis.ApexKit = ApexKit;
    globalThis.$apex = new ApexKit();
    globalThis.Headers = Headers;
    globalThis.Request = Request;
    globalThis.Response = Response;
    globalThis.__wasm_instances = {};

    globalThis.__apex_sync_mem = function(dst, src, len) {
        try {
            new Uint8Array(dst).set(new Uint8Array(src, 0, len));
        } catch (e) {}
    };

    /** Background Queue Orchestration Global */
    globalThis.$queue = {
        spawn: async function(fnOrCode, options = {}) {
            let codeStr = typeof fnOrCode === 'function' ? fnOrCode.toString() : String(fnOrCode || "");
            return await $__native_queue.spawn(codeStr, options);
        },
        status: async function(pid) {
            return await $__native_queue.status(String(pid));
        },
        result: async function(pid) {
            return await $__native_queue.result(String(pid));
        }
    };

    /**
     * Node-compatible `process`, frozen. It exists so npm libraries that sniff
     * `process.env.NODE_ENV` or call `process.nextTick` keep working, and it
     * deliberately carries no host environment: secrets stay behind `$env`.
     */
    globalThis.process = Object.freeze({
        env: Object.freeze({
            NODE_ENV: "production",
            APEXKIT_RUNTIME: "quickjs"
        }),
        version: "v20.0.0",
        versions: Object.freeze({ node: "20.0.0", quickjs: "1.0.0", apexkit: "0.1.0" }),
        platform: "linux",
        arch: "x64",
        pid: 1,
        argv: Object.freeze(["apexkit", "script.js"]),
        cwd: function() { return "/"; },
        nextTick: function(fn) {
            const args = Array.prototype.slice.call(arguments, 1);
            const run = () => fn.apply(null, args);
            if (typeof globalThis.queueMicrotask === "function") globalThis.queueMicrotask(run);
            else if (typeof globalThis.setTimeout === "function") globalThis.setTimeout(run, 0);
            else Promise.resolve().then(run);
        },
        hrtime: function(prev) {
            const ms = Date.now();
            const sec = Math.floor(ms / 1000);
            const ns = (ms % 1000) * 1e6;
            if (!prev) return [sec, ns];
            let ds = sec - prev[0];
            let dn = ns - prev[1];
            if (dn < 0) { ds -= 1; dn += 1e9; }
            return [ds, dn];
        },
        uptime: function() { return 0; },
        memoryUsage: function() { return { rss: 0, heapTotal: 0, heapUsed: 0, external: 0 }; },
        exit: function(code) {
            throw new Error("process.exit(" + (code || 0) + ") is not permitted in ApexKit scripts");
        },
        stdout: { isTTY: false, write: function(chunk) {
            if (globalThis.console && globalThis.console.log) globalThis.console.log(String(chunk).replace(/\n$/, ""));
            return true;
        } },
        stderr: { isTTY: false, write: function(chunk) {
            if (globalThis.console && globalThis.console.error) globalThis.console.error(String(chunk).replace(/\n$/, ""));
            return true;
        } },
        on: function() { return globalThis.process; },
        once: function() { return globalThis.process; },
        off: function() { return globalThis.process; },
        removeListener: function() { return globalThis.process; },
        emit: function() { return false; },
        listeners: function() { return []; }
    });

    globalThis.fetch = async function(url, options = {}) {
        let urlString = typeof url === 'object' && url !== null ? (url.href || url.url || String(url)) : String(url);

        if (!urlString.startsWith("http://") && !urlString.startsWith("https://")) {
            let baseUrl = "http://localhost:5000";
            if (globalThis.$env && globalThis.$env.APP_URL) {
                baseUrl = globalThis.$env.APP_URL;
            }
            urlString = baseUrl.replace(/\/$/, "") + "/" + urlString.replace(/^\//, "");
        }

        let headersObj = {};
        if (options.headers) {
            if (options.headers instanceof Headers) {
                options.headers.forEach((v, k) => headersObj[k] = v);
            } else {
                headersObj = options.headers;
            }
        }

        const signal = options.signal;
        const aborted = (reason) => reason || new Error("The operation was aborted");

        if (signal && signal.aborted) {
            throw aborted(signal.reason);
        }

        const nativePromise = $__native_fetch(urlString, {
            method: options.method || 'GET',
            headers: headersObj,
            body: options.body,
            redirect: options.redirect,
            timeout: options.timeout
        });

        // AbortSignal.timeout() and AbortController both land here. The native
        // request keeps its own timeout; the promise rejects as soon as the
        // caller aborts, which is what a script can observe.
        let nativeRes;
        if (signal && typeof signal.addEventListener === "function") {
            nativeRes = await new Promise((resolve, reject) => {
                const onAbort = () => reject(aborted(signal.reason));
                signal.addEventListener("abort", onAbort, { once: true });
                nativePromise.then(
                    (value) => { signal.removeEventListener("abort", onAbort); resolve(value); },
                    (err) => { signal.removeEventListener("abort", onAbort); reject(err); }
                );
            });
        } else {
            nativeRes = await nativePromise;
        }

        let res = new Response(nativeRes.body, {
            status: nativeRes.status,
            statusText: nativeRes.statusText,
            headers: nativeRes.headers,
            url: nativeRes.url
        });
        res._body_b64 = nativeRes.body_b64;
        res.wallTime = nativeRes.wallTime;
        return res;
    };
"#;

#[derive(Clone)]
pub struct ScriptEngine {
    pub vfs: crate::scripting::module_loader::VfsState,
    pub db: Option<Arc<dyn crate::Db>>,
}

unsafe impl Send for ScriptEngine {}
unsafe impl Sync for ScriptEngine {}

impl ScriptEngine {
    pub async fn new() -> Self {
        Self::with_vfs(crate::scripting::module_loader::VfsState::default(), None).await
    }

    pub async fn with_vfs(
        vfs: crate::scripting::module_loader::VfsState,
        db: Option<Arc<dyn crate::Db>>,
    ) -> Self {
        Self { vfs, db }
    }

    pub async fn run_script(
        &self,
        code: &str,
        input_data: JsonValue,
        context: Arc<dyn ScriptContext>,
        base_url: Option<String>,
        headers: Option<HashMap<String, String>>,
        method: Option<String>,
        url: Option<String>,
    ) -> Result<JsonValue, String> {
        let timeout_secs = std::env::var("SCRIPT_EXECUTION_TIMEOUT")
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(60);

        let total_cpu_budget_ms = std::env::var("SCRIPT_MAX_CPU_MS")
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(1000);

        self.run_script_internal(
            code,
            input_data,
            context,
            base_url,
            headers,
            method,
            url,
            false,
            total_cpu_budget_ms,
            timeout_secs,
        )
        .await
    }

    pub async fn run_background_script(
        &self,
        code: &str,
        input_data: JsonValue,
        context: Arc<dyn ScriptContext>,
        base_url: Option<String>,
        cpu_budget_ms: u64,
        wall_timeout_secs: u64,
    ) -> Result<JsonValue, String> {
        self.run_script_internal(
            code,
            input_data,
            context,
            base_url,
            None,
            None,
            None,
            true,
            cpu_budget_ms,
            wall_timeout_secs,
        )
        .await
    }

    async fn run_script_internal(
        &self,
        code: &str,
        input_data: JsonValue,
        context: Arc<dyn ScriptContext>,
        base_url: Option<String>,
        headers: Option<HashMap<String, String>>,
        method: Option<String>,
        url: Option<String>,
        is_background: bool,
        total_cpu_budget_ms: u64,
        timeout_secs: u64,
    ) -> Result<JsonValue, String> {
        // 1. EXTRACT DYNAMIC SCOPE STRING & RESOLVE CURRENT SCOPED DB
        let scope_str = match context.get_scope() {
            EventScope::Root => "root".to_string(),
            EventScope::Tenant(id) => format!("tenant:{}", id),
            EventScope::Sandbox(id) => format!("sandbox:{}", id),
            _ => "root".to_string(),
        };

        // [CRITICAL FIX] Background Queues bypass the concurrency limit semaphore entirely
        let _permit = if !is_background {
            let sem = get_scoped_semaphore(&scope_str);
            match tokio::time::timeout(std::time::Duration::from_secs(20), sem.acquire_owned())
                .await
            {
                Ok(Ok(p)) => Some(p),
                _ => {
                    return Err(format!(
                        "Execution limit reached for scope '{}'. Too many concurrent scripts running. Please try again later.",
                        scope_str
                    ));
                }
            }
        } else {
            None
        };

        let re_config = Regex::new(r"export\s+const\s+graphql\s*=\s*(\{[\s\S]*?\})(?:;|\n|$)")
            .map_err(|e| e.to_string())?;
        let code_cleaned = re_config.replace_all(code, "").to_string();

        let js_code = transpile_ts(&code_cleaned, "script.ts").unwrap_or(code_cleaned);

        let db_arc = super::builtins::db::resolve_db(None, context.clone())
            .await
            .unwrap_or_else(|_| context.get_db());

        let module_name = format!("/exec_{}.js", uuid::Uuid::new_v4());
        self.vfs.set_file(&scope_str, &module_name, &js_code);
        let module_name_vfs = module_name.clone();
        let scope_str_vfs = scope_str.clone();

        let resolved_base_url = if let Some(u) = base_url {
            u
        } else {
            let db = context.get_db();
            let mut configured = None;
            if let Ok(Some(val)) = db.get_config("general").await {
                if let Some(app_url) = val
                    .get("app_url")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                {
                    configured = Some(app_url.to_string());
                }
            }
            configured
                .or_else(|| std::env::var("APP_URL").ok().filter(|s| !s.is_empty()))
                .unwrap_or_else(|| format!("http://127.0.0.1:{}", context.get_port()))
        };

        let runtime = AsyncRuntime::new().map_err(|e| e.to_string())?;
        let vfs = self.vfs.clone();

        let task_id = crate::scripting::scheduler::get_quantum_scheduler().register_task(
            std::time::Duration::from_millis(total_cpu_budget_ms),
            std::time::Duration::from_millis(10),
        );

        let task = SendWrapper(async move {
            let _guard = crate::scripting::scheduler::QuantumGuard::new(task_id);

            runtime.set_max_stack_size(0).await;

            // 2. INJECT SCOPED DATABASE AND SCOPE IDENTIFIER INTO THE LOADER
            runtime
                .set_loader(
                    super::module_loader::ApexModuleResolver,
                    super::module_loader::ApexModuleLoader {
                        vfs,
                        db: db_arc,
                        scope: scope_str,
                    },
                )
                .await;

            runtime
                .set_interrupt_handler(Some(Box::new(move || {
                    crate::scripting::scheduler::get_quantum_scheduler().check_and_yield(task_id)
                })))
                .await;

            let ctx = AsyncContext::full(&runtime)
                .await
                .map_err(|e| e.to_string())?;

            #[allow(deprecated)]
            let res = rquickjs::async_with!(ctx => |js_ctx| {
                js_ctx.globals().set("__TASK_ID", task_id).unwrap();
                setup_quickjs(&js_ctx, context.clone(), resolved_base_url.clone())?;

                let import_code = format!("import('{}')", module_name);
                let promise: Promise = js_ctx.eval(import_code)
                    .catch(&js_ctx)
                    .map_err(|e| format!("Script Import Error: {}", e))?;

                let module_obj: Object = promise
                    .into_future::<Object>()
                    .await
                    .catch(&js_ctx)
                    .map_err(|e| format!("Script Evaluation Error: {}", e))?;

                let req_data = json!({
                    "url": url.unwrap_or_else(|| "http://localhost".to_string()),
                    "method": method.unwrap_or_else(|| "POST".to_string()),
                    "headers": headers.unwrap_or_default(),
                    "bodyData": input_data
                });

                let js_req_data = to_value(js_ctx.clone(), &req_data).map_err(|e| e.to_string())?;

                let req_class: Function = js_ctx.eval("(data) => new Request(data)").unwrap();
                let request_obj: Object = req_class.call((js_req_data,)).map_err(|e| e.to_string())?;

                let handler: Function = module_obj
                    .get("default")
                    .map_err(|_| "No 'export default' found in script".to_string())?;

                let promise: Promise = handler
                    .call((request_obj,))
                    .catch(&js_ctx)
                    .map_err(|e| {
                        if let Some(err_obj) = js_ctx.catch().as_exception() {
                            let msg = err_obj.message().unwrap_or_default();
                            let stack = err_obj.stack().unwrap_or_default();
                            if !stack.is_empty() {
                                format!("{}: {}\n{}", e, msg, stack)
                            } else {
                                format!("{}: {}", e, msg)
                            }
                        } else {
                            e.to_string()
                        }
                    })?;

                let result_val: rquickjs::Value = promise
                    .into_future::<rquickjs::Value>()
                    .await
                    .catch(&js_ctx)
                    .map_err(|e| {
                        if let Some(err_obj) = js_ctx.catch().as_exception() {
                            let msg = err_obj.message().unwrap_or_default();
                            let stack = err_obj.stack().unwrap_or_default();
                            if !stack.is_empty() {
                                format!("{}: {}\n{}", e, msg, stack)
                            } else {
                                format!("{}: {}", e, msg)
                            }
                        } else {
                            e.to_string()
                        }
                    })?;

                let res_val = if let Some(obj) = result_val.as_object() {
                    if obj.contains_key("body").unwrap_or(false)
                        && obj.contains_key("status").unwrap_or(false)
                    {
                        let status_val: rquickjs::Value = obj
                            .get("status")
                            .unwrap_or(rquickjs::Value::new_null(js_ctx.clone()));
                        let status_code: u16 = from_value(status_val).unwrap_or(200);

                        let headers_map: serde_json::Map<String, serde_json::Value> = obj
                            .get::<_, rquickjs::Object>("_headers_raw")
                            .ok()
                            .and_then(|h| from_value(h.into_value()).ok())
                            .and_then(|v: serde_json::Value| v.as_object().cloned())
                            .unwrap_or_default();

                        let body_val: rquickjs::Value = obj
                            .get("body")
                            .unwrap_or(rquickjs::Value::new_null(js_ctx.clone()));

                        let b64_val: Option<String> = obj.get("_body_b64").ok();

                        let (body_json, is_binary, b64_data) = if let Some(b64) = b64_val {
                            (serde_json::Value::Null, true, Some(b64))
                        } else if let Some(ab) = rquickjs::ArrayBuffer::from_value(body_val.clone()) {
                            let bytes = ab.as_bytes().unwrap_or_default();
                            (serde_json::Value::Null, true, Some(STANDARD.encode(bytes)))
                        } else if let Some(ta) = body_val.as_object() {
                            if let Ok(ab) = ta.get::<_, rquickjs::ArrayBuffer>("buffer") {
                                let offset = ta.get::<_, usize>("byteOffset").unwrap_or(0);
                                let length = ta.get::<_, usize>("byteLength").unwrap_or_else(|_| ab.as_bytes().map(|b| b.len()).unwrap_or(0));
                                if let Some(bytes) = ab.as_bytes() {
                                    let slice = if offset + length <= bytes.len() { &bytes[offset..offset+length] } else { bytes };
                                    (serde_json::Value::Null, true, Some(STANDARD.encode(slice)))
                                } else {
                                    (serde_json::Value::Null, false, None)
                                }
                            } else {
                                let val_json: serde_json::Value = from_value(body_val).unwrap_or(serde_json::Value::Null);
                                (val_json, false, None)
                            }
                        } else if let Some(js_str) = body_val.as_string() {
                            let rust_str = js_str.to_string().unwrap_or_default();
                            let val_json = serde_json::from_str::<serde_json::Value>(&rust_str)
                                .unwrap_or(serde_json::Value::String(rust_str));
                            (val_json, false, None)
                        } else {
                            (from_value(body_val).unwrap_or(serde_json::Value::Null), false, None)
                        };

                        json!({
                            "__is_apex_response": true,
                            "status": status_code,
                            "headers": headers_map,
                            "is_binary": is_binary,
                            "b64": b64_data,
                            "body": body_json
                        })
                    } else {
                        from_value(result_val).unwrap_or(JsonValue::Null)
                    }
                } else {
                    from_value(result_val).unwrap_or(JsonValue::Null)
                };

                js_ctx.run_gc();
                Ok::<JsonValue, String>(res_val)
            }).await;

            runtime.idle().await;
            res
        });

        let result =
            match tokio::time::timeout(std::time::Duration::from_secs(timeout_secs), task).await {
                Ok(res) => res,
                Err(_) => Err(format!("Script timed out after {} seconds.", timeout_secs)),
            };

        self.vfs.remove_file(&scope_str_vfs, &module_name_vfs);

        result
    }

    pub async fn run_hook(
        &self,
        code: &str,
        event_data: JsonValue,
        context: Arc<dyn ScriptContext>,
        base_url: Option<String>,
        _scope: Option<EventScope>,
    ) -> Result<Option<JsonValue>, String> {
        // 1. EXTRACT DYNAMIC SCOPE STRING & RESOLVE CURRENT SCOPED DB
        let scope_str = match context.get_scope() {
            EventScope::Root => "root".to_string(),
            EventScope::Tenant(id) => format!("tenant:{}", id),
            EventScope::Sandbox(id) => format!("sandbox:{}", id),
            _ => "root".to_string(),
        };

        // [CRITICAL FIX] Per-Scope Execution Isolation.
        let sem = get_scoped_semaphore(&scope_str);
        let _permit = match tokio::time::timeout(std::time::Duration::from_secs(20), sem.acquire())
            .await
        {
            Ok(Ok(p)) => p,
            _ => {
                return Err(format!(
                    "Execution limit reached for scope '{}'. Too many concurrent hooks running. Please try again later.",
                    scope_str
                ));
            }
        };

        let re_config = Regex::new(r"export\s+const\s+graphql\s*=\s*(\{[\s\S]*?\})(?:;|\n|$)")
            .map_err(|e| e.to_string())?;
        let code_cleaned = re_config.replace_all(code, "").to_string();

        let js_code = transpile_ts(&code_cleaned, "hook.ts").unwrap_or(code_cleaned);

        let db_arc = super::builtins::db::resolve_db(None, context.clone())
            .await
            .unwrap_or_else(|_| context.get_db());

        let module_name = format!("/exec_hook_{}.js", uuid::Uuid::new_v4());
        self.vfs.set_file(&scope_str, &module_name, &js_code);
        let module_name_vfs = module_name.clone();
        let scope_str_vfs = scope_str.clone();

        let resolved_base_url = if let Some(u) = base_url {
            u
        } else {
            let db = context.get_db();
            let mut configured = None;
            if let Ok(Some(val)) = db.get_config("general").await {
                if let Some(app_url) = val
                    .get("app_url")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                {
                    configured = Some(app_url.to_string());
                }
            }
            configured
                .or_else(|| std::env::var("APP_URL").ok().filter(|s| !s.is_empty()))
                .unwrap_or_else(|| format!("http://127.0.0.1:{}", context.get_port()))
        };

        let timeout_secs = std::env::var("SCRIPT_EXECUTION_TIMEOUT")
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(60); // 1 minute max total wall-clock lifetime

        let total_cpu_budget_ms = std::env::var("SCRIPT_MAX_CPU_MS")
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(1000); // [CRITICAL FIX]: 1 second (1000ms) of pure CPU time maximum

        let runtime = AsyncRuntime::new().map_err(|e| e.to_string())?;
        let vfs = self.vfs.clone();

        let task_id = crate::scripting::scheduler::get_quantum_scheduler().register_task(
            std::time::Duration::from_millis(total_cpu_budget_ms),
            std::time::Duration::from_millis(10),
        );

        let task = SendWrapper(async move {
            let _guard = crate::scripting::scheduler::QuantumGuard::new(task_id);

            runtime.set_max_stack_size(0).await;

            runtime
                .set_interrupt_handler(Some(Box::new(move || {
                    crate::scripting::scheduler::get_quantum_scheduler().check_and_yield(task_id)
                })))
                .await;

            // 2. INJECT SCOPED DATABASE AND SCOPE IDENTIFIER INTO THE LOADER
            runtime
                .set_loader(
                    super::module_loader::ApexModuleResolver,
                    super::module_loader::ApexModuleLoader {
                        vfs,
                        db: db_arc,
                        scope: scope_str,
                    },
                )
                .await;

            let ctx = AsyncContext::full(&runtime)
                .await
                .map_err(|e| e.to_string())?;

            #[allow(deprecated)]
            let res = rquickjs::async_with!(ctx => |js_ctx| {
                js_ctx.globals().set("__TASK_ID", task_id).unwrap();

                // Inject hook name into global scope for internal restrictions (e.g. blocking $realtime inside before_realtime_data_pushed)
                if let Some(trigger_val) = event_data.get("trigger").and_then(|v| v.as_str()) {
                    js_ctx.globals().set("__HOOK_NAME", trigger_val).unwrap();
                }

                setup_quickjs(&js_ctx, context.clone(), resolved_base_url.clone())?;

                let import_code = format!("import('{}')", module_name);
                let promise: Promise = js_ctx.eval(import_code)
                    .catch(&js_ctx)
                    .map_err(|e| format!("Hook Import Error: {}", e))?;

                let module_obj: Object = promise
                    .into_future::<Object>()
                    .await
                    .catch(&js_ctx)
                    .map_err(|e| format!("Hook Evaluation Error: {}", e))?;

                let js_event = to_value(js_ctx.clone(), &event_data).map_err(|e| e.to_string())?;

                let res_val = if let Ok(handler) = module_obj.get::<_, Function>("default") {
                    let promise: Promise = handler
                        .call((js_event,))
                        .catch(&js_ctx)
                        .map_err(|e| {
                            if let Some(err_obj) = js_ctx.catch().as_exception() {
                                let msg = err_obj.message().unwrap_or_default();
                                format!("{}: {}", e, msg)
                            } else {
                                e.to_string()
                            }
                        })?;

                    let result_val: rquickjs::Value = promise
                        .into_future::<rquickjs::Value>()
                        .await
                        .catch(&js_ctx)
                        .map_err(|e| {
                            if let Some(err_obj) = js_ctx.catch().as_exception() {
                                let msg = err_obj.message().unwrap_or_default();
                                format!("{}: {}", e, msg)
                            } else {
                                e.to_string()
                            }
                        })?;

                    if result_val.is_null() || result_val.is_undefined() {
                        None
                    } else if let Some(b) = result_val.as_bool() {
                        if !b {
                            return Err("Hook blocked operation".to_string());
                        }
                        None
                    } else {
                        let json_val: JsonValue = from_value(result_val).map_err(|e| e.to_string())?;
                        Some(json_val)
                    }
                } else {
                    None
                };

                js_ctx.run_gc();
                Ok::<Option<JsonValue>, String>(res_val)
            }).await;

            runtime.idle().await;
            res
        });

        let result =
            match tokio::time::timeout(std::time::Duration::from_secs(timeout_secs), task).await {
                Ok(res) => res,
                Err(_) => Err(format!("Hook timed out after {} seconds.", timeout_secs)),
            };

        self.vfs.remove_file(&scope_str_vfs, &module_name_vfs);

        result
    }
}

fn setup_quickjs<'js>(
    ctx: &rquickjs::Ctx<'js>,
    app_ctx: Arc<dyn ScriptContext>,
    base_url: String,
) -> Result<(), String> {
    // LLRT primitives first: exceptions define DOMException, events needs it,
    // buffer and util build on both. The JS prelude runs after and keeps
    // ApexKit's own URL/Response/fetch, so this layer only adds capability.
    llrt_exceptions::init(ctx).map_err(|e| format!("llrt_exceptions init: {e}"))?;
    llrt_events::init(ctx).map_err(|e| format!("llrt_events init: {e}"))?;
    llrt_buffer::init(ctx).map_err(|e| format!("llrt_buffer init: {e}"))?;
    llrt_util::init(ctx).map_err(|e| format!("llrt_util init: {e}"))?;
    llrt_url::init(ctx).map_err(|e| format!("llrt_url init: {e}"))?;
    llrt_stream_web::init(ctx).map_err(|e| format!("llrt_stream_web init: {e}"))?;
    llrt_crypto::init(ctx).map_err(|e| format!("llrt_crypto init: {e}"))?;
    llrt_abort::init(ctx).map_err(|e| format!("llrt_abort init: {e}"))?;

    ctx.eval::<(), _>(JS_PRELUDE)
        .catch(ctx)
        .map_err(|e| format!("Prelude Error: {}", e))?;

    register_console(ctx, app_ctx.clone())?;
    register_util(ctx, app_ctx.clone())?;
    register_http(ctx, app_ctx.clone())?;
    register_fetch(ctx, app_ctx.clone())?;
    register_file_tools(ctx, app_ctx.clone())?;
    register_fs(ctx, app_ctx.clone())?;
    register_zip(ctx, app_ctx.clone())?;
    register_db(ctx, app_ctx.clone())?;
    register_cmd(ctx, app_ctx.clone())?;
    register_queue(ctx, app_ctx.clone())?;
    register_run(ctx, app_ctx.clone())?;
    register_root(ctx, app_ctx.clone())?;
    register_env(ctx, app_ctx.clone(), base_url)?;
    register_ai(ctx, app_ctx.clone())?;
    register_mail(ctx, app_ctx.clone())?;
    register_realtime(ctx, app_ctx.clone())?;
    register_cache(ctx, app_ctx.clone())?;
    register_wasm(ctx, app_ctx.clone())?;

    Ok(())
}

fn register_run<'js>(
    ctx: &rquickjs::Ctx<'js>,
    app_ctx: Arc<dyn ScriptContext>,
) -> Result<(), String> {
    let globals = ctx.globals();
    let run_obj = Object::new(ctx.clone()).map_err(|e| e.to_string())?;

    let app_ctx_clone = app_ctx.clone();
    let script_fn = Function::new(
        ctx.clone(),
        rquickjs::function::Async(
            move |js_ctx: rquickjs::Ctx<'js>, name: String, payload: rquickjs::Value<'js>| {
                let app = app_ctx_clone.clone();
                async move {
                    let payload_json: JsonValue = from_value(payload).unwrap_or(json!({}));
                    let current_scope = app.get_scope();

                    let local_db = app.get_db();
                    let mut script_opt = local_db.get_script_by_name(&name).await.ok().flatten();
                    let mut exec_scope = current_scope.clone();

                    if script_opt.is_none() && !matches!(current_scope, EventScope::Root) {
                        if let Some(shared) = app.get_shared_script(&name).await {
                            if shared.visibility == "public" {
                                script_opt = Some(shared);
                                exec_scope = EventScope::Root;
                            }
                        }
                    }

                    if let Some(script) = script_opt {
                        if !script.active {
                            let js_err = rquickjs::Exception::from_message(
                                js_ctx.clone(),
                                &format!("Script '{}' is inactive", name),
                            )
                            .unwrap();
                            return Err(js_ctx.throw(js_err.into()));
                        }

                        let mut call_payload = payload_json.clone();
                        if let Some(obj) = call_payload.as_object_mut() {
                            obj.insert("__caller_scope".to_string(), json!(current_scope));
                        }

                        let res = match app
                            .execute_shared_script(script.code, call_payload, exec_scope)
                            .await
                        {
                            Ok(r) => r,
                            Err(e) => {
                                let js_err = rquickjs::Exception::from_message(
                                    js_ctx.clone(),
                                    &format!("Subscript '{}' execution failed: {}", name, e),
                                )
                                .unwrap();
                                return Err(js_ctx.throw(js_err.into()));
                            }
                        };

                        to_value(js_ctx.clone(), &res).map_err(|e| {
                            let js_err = rquickjs::Exception::from_message(
                                js_ctx.clone(),
                                &format!("Failed to serialize subscript return value: {}", e),
                            )
                            .unwrap();
                            js_ctx.throw(js_err.into())
                        })
                    } else {
                        let js_err = rquickjs::Exception::from_message(
                            js_ctx.clone(),
                            &format!("Script '{}' not found", name),
                        )
                        .unwrap();
                        Err(js_ctx.throw(js_err.into()))
                    }
                }
            },
        ),
    )
    .map_err(|e| e.to_string())?;

    run_obj
        .set("script", script_fn)
        .map_err(|e| e.to_string())?;
    globals.set("$run", run_obj).map_err(|e| e.to_string())?;
    Ok(())
}
