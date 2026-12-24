"""Embedded documentation: the `_docs` collection and the apexkit-docs webhook."""

from __future__ import annotations

import time

import api

WEBHOOK = "/api/v1/webhook/apexkit-docs"


def _wait_for_docs(server, timeout: float = 120.0) -> None:
    """Seeding runs on a background task after boot, so poll instead of racing it."""
    deadline = time.time() + timeout
    last = None
    while time.time() < deadline:
        r = server.get("/api/v1/collections/_docs/records", params={"limit": 1})
        if r.status_code == 200:
            last = r.json()
            if last.get("total", 0) > 0:
                return
        time.sleep(2)
    raise AssertionError(f"_docs was never populated: {last}")


def test_docs_collection_is_seeded(server):
    _wait_for_docs(server)

    body = api.ok(server.get("/api/v1/collections/_docs"))
    assert body["name"] == "_docs"

    fields = body["schema"]["fields"]
    assert set(fields) >= {"file_path", "title", "content"}
    assert fields["content"].get("vectorize") is True
    assert body["schema"]["policies"]["create"] == "admin"


def test_docs_records_carry_markdown(server):
    _wait_for_docs(server)

    body = api.ok(server.get("/api/v1/collections/_docs/records", params={"limit": 5}))
    items = api.items_of(body)
    assert items, body
    for rec in items:
        data = rec.get("data", rec)
        assert data["file_path"].endswith(".md")
        assert data["title"]
        assert data["content"].strip()


def test_docs_webhook_get_returns_usage(server):
    r = server.get(WEBHOOK)
    assert r.status_code == 200, r.text
    assert "text/plain" in r.headers.get("content-type", "")
    assert "POST" in r.text and "query" in r.text


def _search(server, payload: dict, timeout: float = 300.0) -> dict:
    """Search, retrying while the worker jobs fill the vector and keyword indexes."""
    deadline = time.time() + timeout
    body = None
    while time.time() < deadline:
        r = server.post(WEBHOOK, json=payload, timeout=180)
        if r.status_code == 200:
            body = r.json()
            if body.get("count", 0) > 0:
                return body
        time.sleep(3)
    raise AssertionError(f"no documentation matches for {payload}: {body}")


def test_docs_webhook_search_finds_matches(server):
    _wait_for_docs(server)
    body = _search(server, {"query": "create a collection", "limit": 3})
    assert body["mode"] in ("vector", "keyword")
    assert 1 <= body["limit"] <= 20

    hit = body["results"][0]
    assert hit["file_path"].endswith(".md")
    assert hit["content"]
    assert hit["title"]


def test_docs_webhook_rejects_missing_query(server):
    r = server.post(WEBHOOK, json={})
    assert r.status_code == 400, r.text


def test_docs_webhook_clamps_limit(server):
    _wait_for_docs(server)
    body = _search(server, {"query": "webhooks", "limit": 500})
    assert body["limit"] == 20


def test_legacy_roles_script_is_gone(server):
    listing = api.ok(server.get("/api/v1/admin/scripts"))
    names = set()
    if isinstance(listing, dict):
        for group in listing.values():
            if isinstance(group, list):
                names.update(s.get("name") for s in group)
    else:
        names.update(s.get("name") for s in listing)

    assert "apex-auth-roles" not in names
    assert "apexkit-docs" in names
