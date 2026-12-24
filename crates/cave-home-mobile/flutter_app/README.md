# cave-home-mobile — a mock-up of the app, on invented data

> **This is not an app for a home.** It shows a home that somebody has made up
> (`MockApiClient`), says that all is well in it, and talks to no hub. No message
> ever arrives (`FakePushService`). Any name with any password is taken, and the
> button for the fingerprint signs in without asking for one. Both first screens
> say so in Turkish, German and English.
>
> [ADR-006](../../../docs/adr/ADR-006-mobile-app-stack.md), about what the app
> is to be made with, is a draft: until the owner has chosen, nothing for a
> platform is added here. What works on a phone today is the
> [page of the home](../../../README.md#from-a-fresh-box-to-the-first-lamp).

Apache-2.0 — © 2026 cave-home contributors

It is written with **Flutter**, which ADR-006 recommends and has not decided.
Per **ADR-007** the default UI uses home-world vocabulary only — there is no
Developer-view toggle on mobile.

## Stack

* Flutter SDK `>= 3.24.0` (record actual pinned version in CI).
* Dart `>= 3.5.0`.
* Material 3 / Material You.
* `provider` for state management (MVP).
* `pubspec.yaml` also names packages for the fingerprint, the position, messages
  and routes. No line of the code uses them.

## What the screens do

Everything here is on invented data and forgotten when the app ends.

| Screen | What it does |
| ------ | ------------ |
| Sign-in | takes any name with any password |
| Fingerprint / Face ID | signs in; it does not ask the phone |
| Start page | five cards with fixed texts |
| Devices, automations, scenes | lists of the made-up home; a switch changes the list |
| Places (`GeofenceService`) | works out whether a position is inside a circle; nothing gives it one |
| Messages (`PushService`) | nothing sends any |
| Languages | the screens are in Turkish; the texts in `l10n/` are not used |

Not there: a connection to a hub, messages, the folders for Android and iOS, and
so nothing that could be installed.

## Layout

```
flutter_app/
  pubspec.yaml
  analysis_options.yaml
  lib/
    main.dart                — entrypoint, MultiProvider wiring
    app.dart                 — MaterialApp + login/dashboard gate
    models/                  — Device, Automation, Scene
    services/                — ApiClient, AuthService, PushService,
                               GeofenceService
    features/
      login/                 — login page (creds + biometric)
      mock_up_note.dart      — says that the home is made up
      dashboard/             — bottom-nav scaffold + home status cards
      devices/               — device list + detail
      automations/           — automation list + toggle
      scenes/                — scene grid + trigger
      settings/              — settings + logout
    l10n/                    — intl_en.arb, intl_tr.arb, intl_de.arb
  test/
    widget_test.dart         — login + dashboard widget tests
    devices_test.dart        — ADR-007 invariant (no technicalId in UI)
    geofence_test.dart       — geofence unit tests
    push_test.dart           — fake push smoke test
```

## Running

```sh
cd crates/cave-home-mobile/flutter_app
flutter pub get
flutter test
```

Last run on 2026-12-24 with Flutter 3.50.4. CI does not run it. `flutter run`
needs a folder for a platform, and there is none.

## What an app would need

All of it waits for ADR-006.

* Wire `flutter-rust-bridge` against the cave-home-binary's Portal API.
* Replace `MockApiClient` with a real REST + websocket client.
* Push: `firebase_messaging` + cave-home back-end relay (Charter §9).
* Geofence background updates: `geolocator` + platform-channel callback.
* Camera live view (Frigate WebRTC).
* OS image's "Add node" QR-pairing wizard.
