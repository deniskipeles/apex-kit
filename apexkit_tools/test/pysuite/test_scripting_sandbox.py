"""Node-compatible virtual modules and the network guard, exercised end to end.

Each test registers a script and invokes it through `/api/v1/webhook/{name}`,
so the assertions run against the real QuickJS engine and the real builtins.
"""

from __future__ import annotations

import uuid

import api

SCRIPT_TEMPLATE = "export default async function(req) {{\n{}\n}}\n"


def run_script(server, body: str, payload: dict | None = None) -> dict:
    """Register `body` as a script and return its JSON result."""
    name = f"sbx-{uuid.uuid4().hex[:8]}"
    api.ok(
        server.post(
            "/api/v1/admin/scripts",
            json={
                "name": name,
                "code": SCRIPT_TEMPLATE.format(body),
                "trigger_type": "manual",
                "active": True,
            },
        )
    )
    return api.ok(server.post(f"/api/v1/webhook/{name}", json=payload or {}))


def test_node_fs_promises_round_trip(server):
    result = run_script(
        server,
        """
  const fs = await import("node:fs/promises");
  const file = "sandbox-" + Math.random().toString(36).slice(2) + ".txt";
  await fs.writeFile(file, "hello-node-fs");
  const text = await fs.readFile(file, "utf8");
  const bytes = await fs.readFile(file);
  const info = await fs.stat(file);
  await fs.appendFile(file, "!");
  const appended = await fs.readFile(file, "utf8");
  const entries = await fs.readdir(".");
  await fs.rm(file);
  return {
    text,
    appended,
    byteLength: bytes.length,
    size: info.size,
    isFile: info.isFile(),
    listed: entries.includes(file),
  };
""",
    )
    assert result["text"] == "hello-node-fs"
    assert result["appended"] == "hello-node-fs!"
    assert result["byteLength"] == len("hello-node-fs")
    assert result["size"] == len("hello-node-fs")
    assert result["isFile"] is True
    assert result["listed"] is True


def test_node_fs_read_missing_file_reports_enoent(server):
    result = run_script(
        server,
        """
  const fs = await import("node:fs/promises");
  const missing = "definitely-missing-" + Math.random().toString(36).slice(2);
  try {
    await fs.readFile(missing, "utf8");
    return { code: "no-error" };
  } catch (e) {
    return { code: e.code, syscall: e.syscall };
  }
""",
    )
    assert result["code"] == "ENOENT"
    assert result["syscall"] == "open"


def test_node_fs_sync_calls_explain_the_async_only_filesystem(server):
    result = run_script(
        server,
        """
  const fs = await import("node:fs");
  try {
    fs.readFileSync("x.txt");
    return { message: "no-error" };
  } catch (e) {
    return { message: e.message };
  }
""",
    )
    assert "async-only" in result["message"]


def test_node_process_is_frozen_and_carries_no_host_env(server):
    result = run_script(
        server,
        """
  const { env, version, platform } = await import("node:process");
  let frozen = false;
  try {
    env.SECRET = "leak";
  } catch (e) {
    frozen = true;
  }
  return {
    frozen,
    nodeEnv: env.NODE_ENV,
    version,
    platform,
    leaked: Object.prototype.hasOwnProperty.call(env, "SECRET"),
  };
""",
    )
    assert result["frozen"] is True
    assert result["nodeEnv"] == "production"
    assert result["version"].startswith("v")
    assert result["platform"] == "linux"
    assert result["leaked"] is False


def test_node_path_buffer_and_crypto_are_available(server):
    result = run_script(
        server,
        """
  const path = await import("node:path");
  const { Buffer } = await import("node:buffer");
  const { createHash } = await import("node:crypto");
  return {
    joined: path.join("a", "b.txt"),
    base: path.basename("/x/y.txt"),
    hex: Buffer.from("hi").toString("hex"),
    sha: createHash("sha256").update("abc").digest("hex"),
  };
""",
    )
    assert result["joined"] == "a/b.txt"
    assert result["base"] == "y.txt"
    assert result["hex"] == "6869"
    expected = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    assert result["sha"] == expected


def test_host_modules_are_refused(server):
    result = run_script(
        server,
        """
  const out = {};
  for (const name of ["node:child_process", "node:net", "node:vm"]) {
    try {
      await import(name);
      out[name] = "loaded";
    } catch (e) {
      out[name] = String((e && e.message) || e);
    }
  }
  return out;
""",
    )
    assert "not available" in result["node:child_process"]
    assert "not available" in result["node:net"]
    assert "not available" in result["node:vm"]


def test_node_fs_module_is_served_by_the_sandbox_shim(server):
    result = run_script(
        server,
        """
  const fs = await import("node:fs");
  return {
    hasPromises: typeof fs.promises.readFile === "function",
    hasConstants: typeof fs.constants.F_OK === "number",
  };
""",
    )
    assert result["hasPromises"] is True
    assert result["hasConstants"] is True


def test_non_http_schemes_are_refused(server):
    result = run_script(
        server,
        """
  const out = {};
  for (const url of ["file:///etc/passwd", "gopher://example.com/"]) {
    try {
      await $http.get(url);
      out[url] = "fetched";
    } catch (e) {
      out[url] = String((e && e.message) || e);
    }
  }
  return out;
""",
    )
    assert "Blocked URL scheme" in result["file:///etc/passwd"]
    assert "Blocked URL scheme" in result["gopher://example.com/"]


def test_response_json_accepts_a_byte_order_mark(server):
    result = run_script(
        server,
        """
  const res = new Response("\\uFEFF{\\"ok\\":true}");
  return { parsed: await res.json() };
""",
    )
    assert result["parsed"] == {"ok": True}


def test_node_console_methods_missing_from_the_runtime_fall_back_to_log(server):
    result = run_script(
        server,
        """
  const con = await import("node:console");
  con.debug("debug-falls-back");
  con.trace("trace-falls-back");
  con.log("plain-log");
  return {
    hasLog: typeof con.log === "function",
    hasDebug: typeof con.debug === "function",
    hasError: typeof con.error === "function",
  };
""",
    )
    assert result == {"hasLog": True, "hasDebug": True, "hasError": True}
