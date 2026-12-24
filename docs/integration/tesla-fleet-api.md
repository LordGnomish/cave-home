<!-- SPDX-License-Identifier: Apache-2.0 -->
# Tesla Fleet API integration (`cave-home-tesla`)

`cave-home-tesla` is the home-energy adapter for Tesla Powerwall / solar / energy
sites. It speaks two surfaces:

- the **Fleet API** cloud control plane (OAuth2-PKCE, the
  `/api/1/energy_sites/*` endpoints), and
- the **Powerwall local Gateway** on your LAN (a low-latency fallback).

> **It does not work in a home yet.** This is a library, and `cave-home run` does
> not start it. It has no connection to Tesla either: it builds the requests and
> reads the answers, and what would carry them (`HttpTransport`) exists only for
> its tests. No real Powerwall and no real account has been tried. What follows
> is for whoever finishes it.

## 1. Register a Fleet API application

1. Sign in at <https://developer.tesla.com> and create an application.
2. Note your **client id** and **client secret**.
3. Add a **redirect URI** — for the loopback desktop/CLI flow use
   `https://localhost:8443/callback`.
4. Request the energy scopes: `openid`, `offline_access`, `energy_device_data`,
   `energy_cmds`.
5. Host the public key / complete partner-token registration per Tesla's current
   onboarding (region-specific).

## 2. The settings

There is nothing to write into `configuration.yaml`: the home does nothing with
`tesla:`, and `cave-home check-config` says so. `TeslaConfig`
(`crates/cave-home-tesla/src/config.rs`) is what a program would give to the
library: the region, the energy site, the client id and the address to come back
to, and a Powerwall gateway in the home network. No program fills it in, and
nothing reads the environment for it.

Secrets are wrapped in `Secret`, which hides them in every `Debug` and `Display`.

## 3. Authenticate (OAuth2 PKCE)

The flow is the standard Authorization-Code + PKCE (S256):

1. Generate a PKCE pair (`PkcePair::generate(entropy)`), build the authorize URL
   (`authorize_url`) and open it.
2. Approve access; Tesla redirects to your `redirect_uri` with `?code=...`.
3. Exchange the code (`token_exchange_body` → POST to the token endpoint) using
   the PKCE `code_verifier`.
4. Keep the resulting `Credentials` (access + refresh token, expiry, region).

The library says where tokens are to be stored, and writes nothing itself:

```
~/.cave-home/tesla-credentials.json   (mode 0600, owner-only)
```

It also says when an access token has to be refreshed, and has the request for it
(`refresh_body`). Nobody sends it yet.

## 4. Find your energy site id

`GET /api/1/products` returns vehicles and energy sites mixed; the energy
products carry an `energy_site_id`. Put that value in `site_id`.

## 5. What the library has

| Action                              | Trait method                |
|-------------------------------------|-----------------------------|
| Live flow + battery                 | `get_power_flow`            |
| Site status (mode, storm, reserve)  | `get_status`                |
| Set operation mode                  | `set_operation_mode`        |
| Set backup reserve                  | `set_backup_reserve`        |
| History                             | `get_history`               |

These are calls for a program. `cave-home run` does not make them yet, and there
is no command for them.

The page of the home shows none of this.

## 6. Resilience & limits

- **Rate limit:** one request / 30 s **per endpoint**, enforced client-side;
  HTTP 429 is retried with exponential back-off (capped).
- **Cache:** the last good reading is served for up to **5 minutes** if the
  cloud is briefly unreachable, so the household surfaces keep working.
- **Local fallback:** if a Powerwall gateway is configured, the live flow can be
  read straight off the LAN.

## 7. Observability

Numbers the library counts, in the text format of Prometheus; no program shows
them:

```
tesla_pv_power_watts
tesla_battery_soc_percent
tesla_grid_import_watts
tesla_grid_export_watts
tesla_api_request_duration_seconds{endpoint="…"}   (summary: _count / _sum)
tesla_api_errors_total{endpoint="…",status="…"}
```

## Scope note (Phase 1b)

What is missing is the way into a home, and the real `reqwest`/TLS transport (cloud + self-signed
gateway). The rest — PKCE, rate limiting, back-off, request building,
parsing, the domain mapping and the cache — is tested
against an in-crate `MockTransport`. See `crates/cave-home-tesla/parity.manifest.toml`.
