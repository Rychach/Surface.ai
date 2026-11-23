# Native mobile wrapper setup

## iOS

Add `mobile/ios/CloudSurfLocationService.swift` to the iOS target and include these `Info.plist` keys:

- `NSLocationWhenInUseUsageDescription`
- `NSLocationAlwaysAndWhenInUseUsageDescription` if background tracking is required

Use a local-network server URL such as `http://192.168.1.20:8787` while the phone and Rust host share a network. Enable Local Network access if the app needs to discover or reach local devices.

## Android

Add `mobile/android/src/main/kotlin/com/cloudsurf/mobile/CloudSurfLocationService.kt` to an Android app. The app needs:

- `android.permission.ACCESS_FINE_LOCATION`
- `android.permission.ACCESS_COARSE_LOCATION`
- `android.permission.ACCESS_BACKGROUND_LOCATION` only when background tracking is justified
- `android.permission.INTERNET`

The Kotlin wrapper expects Google Play services Location, Kotlin serialization, and OkHttp. Request runtime location permission before calling `start()`.

## Coyote integration boundary

The wrappers expose `CoyoteTelemetrySource` and `CoyoteBridge`. They accept validated alert JSON from an authorized Coyote integration or platform bridge. They do not scrape, reverse-engineer, or claim access to a private Coyote API. The bridge payload is:

```json
{"kind":"fixed_camera","distance_m":300,"speed_limit_kmh":50,"confidence":0.95}
```

## Production activation requirements

This repository cannot obtain Coyote credentials or activate a provider account. Request an approved Coyote SDK or webhook integration directly from Coyote. You need:

- The official SDK package or provider webhook specification.
- A registered production callback URL reachable by Coyote.
- The exact signature header and canonicalization rules.
- The signing algorithm and encoding, such as HMAC-SHA256 hex or Base64.
- A provider-issued webhook secret or public-key verification material.
- A sandbox/test sender and sample signed payload.
- Confirmation that the alert data may be displayed and spoken by this application.

The current Rust endpoint is:

```text
POST /coyote/webhook
X-Coyote-Signature: <hex HMAC-SHA256 signature>
```

It currently expects `COYOTE_WEBHOOK_SECRET` and verifies the raw request body using HMAC-SHA256. Do not use this endpoint until Coyote confirms that contract; adapt `src/coyote.rs` to the official algorithm and header if their specification differs.

Never commit `COYOTE_WEBHOOK_SECRET`, provider tokens, or private keys. Set them through the process environment or a secret manager.


The mobile phone must reach the Rust host over the same network. Set `HUD_BIND_HOST=0.0.0.0` and run:

```bash
HUD_BIND_HOST=0.0.0.0 cargo run -- hud-server 8787
```

Use the host machine's LAN address in the mobile app, not `127.0.0.1`.
