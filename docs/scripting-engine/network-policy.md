# Network Policy

Scripts make outbound requests through `fetch`, `$http`, and remote `import`.
All three pass through an SSRF guard that decides which addresses are reachable.
Source: [`crates/apexkit-core/src/scripting/builtins/http.rs`](../../crates/apexkit-core/src/scripting/builtins/http.rs).

## Why it exists

A script runs inside the server process. Without a guard, `fetch("http://169.254.169.254/latest/meta-data/")`
would read cloud instance credentials, `fetch("http://127.0.0.1:5000/api/v1/root/...")`
would reach admin endpoints with the server's own trust, and a DNS name that
resolves to `10.0.0.5` would expose the private LAN. The guard closes all three.

## Access levels

Every request is classified into one of three levels before a socket is opened:

| Level | Grants | Assigned when |
| :--- | :--- | :--- |
| `PublicOnly` | Globally routable addresses | Default for tenant and sandbox scripts |
| `LoopbackOnly` | Public addresses plus `localhost`/`127.0.0.1` on the server's own port | A scoped script calls back into ApexKit's own port |
| `All` | Anything | Root scripts, or an operator allowlist match |

`LoopbackOnly` exists so a tenant script can call an API endpoint on the same
instance (for example to trigger a webhook) without opening the rest of loopback.

## Reserved addresses

`PublicOnly` and `LoopbackOnly` both refuse the following, at pre-flight and
again for every DNS answer:

| IPv4 | Reason |
| :--- | :--- |
| `127.0.0.0/8` | Loopback |
| `10/8`, `172.16/12`, `192.168/16` | Private LAN |
| `169.254.0.0/16` | Link-local, including the `169.254.169.254` metadata endpoint on AWS, GCP, and Azure |
| `100.64.0.0/10` | CGNAT |
| `0.0.0.0`, `255.255.255.255` | Unspecified, broadcast |
| `224.0.0.0/4` | Multicast |
| `192.0.0.0/24` | IETF protocol assignments |
| `198.18.0.0/15` | Benchmarking |
| `192.0.2.0/24`, `198.51.100.0/24`, `203.0.113.0/24` | Documentation |

| IPv6 | Reason |
| :--- | :--- |
| `::1` | Loopback |
| `::` | Unspecified |
| `fc00::/7` | Unique local |
| `fe80::/10` | Link-local |
| `ff00::/8` | Multicast |
| IPv4-mapped forms | Re-checked against the IPv4 table |

Internal hostnames are refused too: `localhost` and `*.localhost` (unless the
port is the server's own), plus anything ending in `.internal`, `.local`,
`.localdomain`, or `.lan`.

## Three enforcement layers

Each layer alone is bypassable, so all three run:

1. **Pre-flight** — `classify_url` parses the URL and applies the policy before
   any connection. Catches literal IPs, `file://` and other non-HTTP schemes,
   and hex/octal IP spellings (`0x7f.1`, `0177.0.0.1`) that a naive string check
   would miss.
2. **DNS resolution** — `SsrfSafeResolver` is installed as reqwest's resolver and
   re-checks every address the name resolves to. A hostname that passes
   pre-flight but resolves to a reserved address is refused, which also defeats
   DNS rebinding that flips the record between check and connect.
3. **Redirects** — a custom redirect policy re-applies the policy to every hop
   and caps the chain at 10 redirects. A public host that answers `302` to
   `http://169.254.169.254/` cannot smuggle the request through.

## Configuration

| Variable | Effect |
| :--- | :--- |
| `APEXKIT_NET_ALLOW` | Non-empty turns the allowlist on. Only matching hosts are reachable — **by anyone, including root**. |
| `APEXKIT_NET_DENY` | Matching hosts are refused. Evaluated first, so it beats the allowlist. |

Both take a list separated by spaces, commas, or semicolons, matched
case-insensitively against the hostname:

```bash
# Only these two upstreams are reachable; everything else fails.
APEXKIT_NET_ALLOW="api.stripe.com *.example.com"

# Reach everything public except one host.
APEXKIT_NET_DENY="internal.example.com"
```

Matching rules:

- A pattern matches the host itself and any subdomain:
  `example.com` matches `example.com` and `api.example.com`, but **not**
  `notexample.com`.
- `*.example.com` and `.example.com` are normalised to `example.com`, so they
  behave the same as the bare form.
- Patterns match hostnames only. A pattern cannot restrict by port, and a
  literal IP pattern must be written as the full address.

Precedence, in order:

```
1. APEXKIT_NET_DENY match      → refused
2. APEXKIT_NET_ALLOW non-empty → match grants All, no match refuses
3. root scope                  → All
4. loopback on the server port → LoopbackOnly
5. anything else               → PublicOnly, reserved addresses refused
```

Note the consequence of step 2: setting `APEXKIT_NET_ALLOW` does not widen
access, it narrows it to the listed hosts. That is intentional — an operator who
writes an allowlist is declaring the complete set of permitted upstreams.

## Failure messages

| Message | Meaning |
| :--- | :--- |
| `Network request to '<host>' denied by APEXKIT_NET_DENY` | Denylist match |
| `Network request to '<host>' is not in APEXKIT_NET_ALLOW` | Allowlist is active and the host is not on it |
| `SSRF blocked: '<host>' is a private or reserved address` | Literal IP in reserved space |
| `SSRF blocked: internal hostname '<host>'` | `.internal`, `.local`, `.localdomain`, `.lan`, or loopback without the right port |
| `SSRF blocked: '<host>' resolved to a reserved address` | DNS answer refused |
| `SSRF blocked: redirect to '<url>' is not permitted` | Redirect hop refused |
| `Network request blocked: only http:// and https:// are permitted` | Non-HTTP scheme |
| `HTTP request rejected: Scope '<scope>' exceeded concurrent fetch limits.` | Semaphore, not policy — 5 concurrent requests per scope, 30 s wait |

## Testing the policy

Two layers of tests cover it:

- Nine unit tests in `http.rs::net_policy_tests` exercise classification
  directly: reserved ranges, public addresses, root bypass, allowlist override,
  denylist precedence, hex/octal normalisation, own-port loopback, and
  lookalike-domain suffix matching.
- End-to-end cases in
  [`apexkit_tools/test/pysuite/test_scripting_sandbox.py`](../../apexkit_tools/test/pysuite/test_scripting_sandbox.py)
  drive real scripts against a running server.

## Known limits

- **Remote imports are only partially guarded.** `guard_remote_url` checks the
  literal host, but the blocking `ureq` client resolves DNS and follows
  redirects itself, outside `SsrfSafeResolver` and the reqwest redirect policy.
  Prefer `fetch` for untrusted URLs.
- **The guard is per-process configuration.** Changing `APEXKIT_NET_ALLOW` or
  `APEXKIT_NET_DENY` requires a restart.
- **Clients are pooled per access level.** A change in policy is picked up on
  the next classification, not by rebuilding a client mid-request.
