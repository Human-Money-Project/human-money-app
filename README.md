<div align="center">

<img src="src/assets/logo.png" alt="Human Money Logo" width="100" />

# Human Money

**Your trust as currency — from individual promises to regional currencies.**

An open-source **desktop and mobile app** — offline-capable, self-determined, and built on real human trust, with no banks, no blockchain, no fees, and no central accounts.

[![Build Status](https://github.com/Human-Money-Project/human-money-app/actions/workflows/release.yml/badge.svg)](https://github.com/Human-Money-Project/human-money-app/actions)
[![License: Apache-2.0](https://img.shields.io/badge/License-Apache_2.0-blue.svg)](LICENSE)
[![Version](https://img.shields.io/badge/version-0.12.6-blue)](https://github.com/Human-Money-Project/human-money-app/releases)
[![Platform](https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux%20%7C%20Android-lightgrey)](https://github.com/Human-Money-Project/human-money-app/releases)
[![Languages](https://img.shields.io/badge/languages-EN%20%7C%20DE%20%7C%20ES%20%7C%20FR%20%7C%20IT-green)](#-localization)
[![Status: Beta](https://img.shields.io/badge/status-Pre--Launch%20Beta-orange)](#%EF%B8%8F-status--disclaimer)

> **Pre-Launch Beta (`v0.12.6`):** Start 100% offline in seconds with built-in test vouchers (**FreeTaler**), explore local trust circles and the marketplace, or host your own lightweight community postbox. Not recommended for high-value production use until v1.0 launch.

</div>

---

## 🌱 A Human-Centered Paradigm for Value Exchange

Human Money is a quiet, practical everyday tool built on a simple idea: **people create value through real work, skills, goods, and mutual promises — not through banks, mining rigs, or central gatekeepers.** Communities freely define their own voucher standards without central planning, fixed exchange rates, or transaction fees. *"Trust people, verify math."*

| Traditional Money / Crypto | Human Money |
|---|---|
| Trustless — math tries to replace human trust | **Trust-aware** — personal contacts and real reputation come first |
| Global consensus or central bank ledger required | **Self-contained vouchers** — every voucher works 100% offline |
| Mining, staking, gas fees, or bank accounts | **Free local start** — zero fees, zero accounts, zero custody |
| Central issuer controls supply | **Human-backed** — anyone or any community can issue promises |
| Wealth tends to concentrate centrally | **Circular & regional** — value naturally flows back to its issuer |

---

## 📸 Screenshots

*Captured live from real offline **FreeTaler (`TEST-Taler`)** test voucher transfers between Alice and Bob — no mocked UI.*

<table>
  <tr>
    <td width="64%" valign="top">
      <img src="docs/screenshots/dashboard.png" alt="Desktop Dashboard with real FreeTaler balance and activity" width="100%" />
      <br /><sub><b>Dashboard (Desktop):</b> Live <code>TEST-Taler</code> balance and verified incoming/outgoing transfers.</sub>
    </td>
    <td width="36%" valign="top" align="center">
      <img src="docs/screenshots/mobile_dashboard.png" alt="Mobile Dashboard (Android / Smartphone viewport)" width="100%" />
      <br /><sub><b>Mobile View:</b> Same full app for daily use on the go (Android APK &amp; responsive shell).</sub>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/screenshots/send.png" alt="Send Vouchers with recipient trust badge and automatic change" width="100%" />
      <br /><sub><b>Send Vouchers:</b> Contact trust signal, automatic change splitting, and stealth privacy by default.</sub>
    </td>
    <td width="50%" valign="top">
      <img src="docs/screenshots/create_voucher.png" alt="Create FreeTaler Voucher" width="100%" />
      <br /><sub><b>Create Voucher:</b> Issue vouchers based on time, everyday currencies, or custom community standards in seconds.</sub>
    </td>
  </tr>
</table>

---

## 💡 How It Works

### 1. Portable Value Promises (100% Offline-First)

Every voucher is a self-contained, cryptographically chained JSON document (`ProofChain`). You can hand vouchers over face-to-face via QR code, `.transfer` file, messenger, or email — **no internet connection required**.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/architecture-dark.svg" />
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/architecture-light.svg" />
    <img src="docs/assets/architecture-light.svg" alt="Direct offline exchange between Alice, Bob, and Carol with optional blind servers above" width="760" />
  </picture>
</p>

```text
1. Alice issues a voucher backed by her skills (e.g. 10 hours of carpentry or repair work)
       ↓
2. She pays Bob, who passes part of it to Carol, who pays Dave...
       ↓
3. Eventually the voucher returns to Alice — she honors it with the promised work
       ↓
4. Value circulates locally and settles cleanly, without debt traps or gatekeepers
```

### 2. Offline Fraud Detection + Optional Online Protection

- **Offline Safety (`SST V5`):** If someone deliberately double-spends a voucher offline, conflicting signatures contain a Pedersen-VRF Sigma proof (`SST V5`) that mathematically exposes the offender's identity when paths converge — while honest mistakes (like an accidental restore) can be resolved transparently with the affected party through social reconciliation.
- **Two Honest Signals:** The app clearly separates *"Do I know and trust the issuer?"* (Web of Trust) from *"Was double-spending checked online?"* (optional Layer-2 lock check). Offline payments among people you trust are normal everyday life.
- **Optional Online Postbox & Lock ([`human-money-postbox`](https://github.com/Human-Money-Project/human-money-postbox)):** Want automatic delivery, encrypted backups, and preventive double-spend checks with strangers? Connect a public community postbox or export a **pre-configured 7-file PHP ZIP** (runs on ordinary shared web hosting) or Rust postbox bundle right from **Settings**.
- **Permanent Phase-2 Horizon ([`human-money-node`](https://github.com/Human-Money-Project/human-money-node)):** As communities grow, cooperative notary cells & trust-based alliances (*HMNN v2+*, active `2.0.0-alpha.4`) coexist permanently alongside `human-money-postbox` on equal footing — giving groups worldwide stranger-protection with zero blockchain and zero Euro protocol clearing.

---

## 🎫 Voucher Standards

A **standard** defines the rules for a voucher type (unit, divisibility, validity period, required guarantors, and custom CEL rules).

| Standard | Description | Status |
|---|---|---|
| **FreeTaler** | Divisible test standard (`TEST-Taler`, 0 guarantors required) — ideal for trying every flow safely | Included |
| **Custom** | Any neighborhood, club, business, or region can define its own TOML + CEL voucher standard — based on time, everyday currencies, or goods and services | Open standard |

---

## ✨ App Features

### 🧭 Built for Everyday Clarity
- **Simple Mode (Default) & Expert Mode:** Progressive disclosure keeps everyday paying, receiving, and creating calm and jargon-free (`UX_GLOSSARY.md`), while Expert Mode reveals full cryptographic details, diagnostic logs, and raw identifiers.
- **5 Full Languages:** English, German, Spanish, French, and Italian with automatic detection and instant switching.
- **Desktop & Mobile (Android):** Responsive Tauri v2 app across Windows, macOS, Linux, and Android (`content://` file handling, QR scanning, deep links).

### 🤝 Trust, Contacts & Local Marketplace (`humoco-wot` & `humoco-market`)
- **Subjective Web of Trust:** Rate contacts locally (0–3), see bridge contacts via `<TrustBadge />`, verify community/provider seals (`BinaryFuse64`), and propagate signed server offender proofs — with **zero global credit scores**.
- **Signed Business Cards (`.hmcard`) & Marketplace:** Share skills, offers, and local ads with privacy-safe radius filtering and encrypted media — plus passive local balances showing how much you already hold from someone.
- **Payment Requests (`humoco://pay`):** Request specific amounts and standards via QR or link, optionally attaching your own 1-hop trust list for new contacts.

### 🔒 Identity, Privacy & Recovery
- **Stealth Privacy by Default:** Shielded transfers protect sender identities from casual observers on the chain, while fraud still mathematically exposes cheaters.
- **Quick-PIN & Cashier Mode (`DailyPay` / `ReceiveOnly`):** Fast everyday sign-in and restricted staff/shop till sessions that never expose your recovery words (`MnemonicVaultPayload` isolation).
- **Backup, Emergency Sheet & Social Recovery:** Encrypted `.hmcbackup` exports, printable 1-page Emergency Kits (`@media print`), `WalletSeal` rollback protection, and Shamir GF(256) Guardian Recovery via trusted contacts.

### 📬 Zero-Knowledge Comfort Sync & Self-Hosting
- **Own Postbox in Minutes:** Export an overwrite-safe 7-file PHP archive or turnkey Rust/Docker setup directly inside Settings.
- **Guided Host Relocation & Orderly Sunset:** Move your server domain cleanly in two guided steps or wind down a server gracefully without stranding active vouchers.
- **Encrypted Cloud Backups & Async Inbox:** AEAD-encrypted backups (`HMBKP002` + delta channel) and ticket-authenticated async payments (`HMPOST02`) — servers never see plaintext vouchers, contacts, or balances.
- **Signed Update Checks:** Opt-in, zero-tracking update verification using offline Ed25519 release manifests.

---

## 🏗️ Ecosystem & Architecture

`human-money-app` brings together the shared Rust crates of the [**Human Money Project**](https://github.com/Human-Money-Project):

```mermaid
graph TD
    subgraph Frontend["React 19 + Tailwind CSS v4 (5 Locales)"]
        UI["Simple / Expert UI Components"]
        Services["TypeScript Services & Deep Links"]
        UI -->|"typed calls"| Services
    end

    subgraph Bridge["Tauri v2 Rust Bridge (src-tauri)"]
        Commands["IPC Commands & AccessMode Guard"]
        Market["humoco-market (Cards, QR, Shamir, AEAD Sync)"]
        Commands <--> Market
    end

    subgraph Protocol["Shared Sovereign Rust Crates"]
        Core["human_money_core\n(ProofChain, SST V5, CEL, FileStorage)"]
        WoT["humoco-wot\n(Ego Graph, BinaryFuse64 Seals)"]
        Proto["humoco-proto\n(N = 1 Locks & Phase-2 hmnn Wire)"]
        Core --> Proto
    end

    subgraph OptionalL2["Optional Zero-Knowledge Layer 2 (Coexisting)"]
        Sync["human-money-postbox (v1.0 Online-Postfach\nN = 1 Lock, PHP >= 8.1 / Rust)"]
        Node["human-money-node (Phase-2 Active\nHMNN v2+ Notary Cells & Alliances)"]
    end

    Services -->|"invoke()"| Commands
    Commands --> Core
    Commands --> WoT
    Market --> Core
    Bridge -.->|"HTTPS"| Sync
    Core -.->|"Future Cell Anchor"| Node
```

- [`human-money-core`](https://github.com/Human-Money-Project/human-money-core) — Sovereign L1 voucher engine, SST V5, CEL, `FileStorage`, WASM bindings
- [`humoco-proto`](https://github.com/Human-Money-Project/humoco-proto) — Shared `#![forbid(unsafe_code)]` wire formats & verifiers
- [`humoco-web-of-trust`](https://github.com/Human-Money-Project/humoco-web-of-trust) — Standalone subjective Web of Trust crate (`ADR 00–10`)
- [`human-money-postbox`](https://github.com/Human-Money-Project/human-money-postbox) — Zero-knowledge comfort postbox & `N = 1` lock server (PHP & Rust)
- [`human-money-node`](https://github.com/Human-Money-Project/human-money-node) — Phase-2 cooperative notary cells & alliances (`2.0.0-alpha.4`)

---

## 🚀 Getting Started

### Prerequisites

- [Rust & Cargo](https://www.rust-lang.org/tools/install) (pinned `1.94.1` in `src-tauri/Cargo.toml`)
- [Node.js (v22+) & npm](https://nodejs.org/)
- [Tauri v2 system prerequisites](https://v2.tauri.app/start/prerequisites/) (for Android builds: JDK 21, Android SDK 36 & NDK 28)

### Clone & Run Locally

`human-money-app` links its sibling Rust crates (`human-money-core`, `humoco-proto`, `humoco-web-of-trust`, and `human-money-postbox`) from a shared parent folder:

```sh
# 1. Clone the sibling repositories side-by-side
git clone https://github.com/Human-Money-Project/human-money-app.git
git clone https://github.com/Human-Money-Project/human-money-core.git
git clone https://github.com/Human-Money-Project/humoco-proto.git
git clone https://github.com/Human-Money-Project/humoco-web-of-trust.git
git clone https://github.com/Human-Money-Project/human-money-postbox.git

# 2. Install frontend dependencies and start Desktop dev mode
cd human-money-app
npm ci
npm run tauri dev
```

Pre-built Desktop installers (Windows, macOS, Linux) and Android APKs are published on the [**Releases page**](https://github.com/Human-Money-Project/human-money-app/releases).

#### Android via Obtainium (instant GitHub updates)

To get automatic Android updates directly from GitHub Releases without waiting for store queues, add this repository in [Obtainium](https://obtainium.imranr.dev/):

- **Source URL:** `https://github.com/Human-Money-Project/human-money-app`
- **APK filter regex (optional):** `android-fdroid-.*2\.apk$` for `arm64-v8a` (most phones, smaller), `android-fdroid-.*1\.apk$` for 32-bit `armeabi-v7a`, or `android-universal\.apk$` for the combined package.

The `android-fdroid-*.apk` builds use the same release signing key as our planned official F-Droid listing, so switching later works seamlessly as a regular update.

---

## 🧪 Testing & Localization

```sh
# Full quality gate (Frontend + IPC contracts + Rust Clippy + src-tauri & humoco-market tests)
./run-tests.sh --quiet

# Check Tauri JS/Rust version alignment and 5-locale translation parity
npm run check-versions
npm run i18n:check

# Automated UI tour & headless multi-agent simulation
npm run tour:auto
```

---

## 🤝 Community & Support

The **Menschlich Miteinander** association supports this project. Their mission: *"Redesigning the tools of exchange — for more self-determination, genuine community, and living diversity."*

- 🌐 **Website:** [menschlich-miteinander.org](https://menschlich-miteinander.org/en/)
- ❓ **FAQ:** [Read the FAQ](docs/faq/FAQ.md)
- 🐛 **Issues & Feedback:** [Open an issue](https://github.com/Human-Money-Project/human-money-app/issues)

---

## ⚠️ Status & Disclaimer

This software is in **Pre-Launch Beta (`v0.12.6`)**. Core voucher, Web of Trust, marketplace, backup, and `human-money-postbox` workflows are thoroughly tested and ready for community pilots, experimentation, and developer evaluation — not yet for high-value production use. This is **not** a cryptocurrency, investment instrument, or financial product.

## 📄 License

Licensed under the **Apache License 2.0** — see [`LICENSE`](LICENSE) for details.

<div align="center">

*"Money is not an unchangeable fact — it is a social agreement that can open new spaces for cooperation and collective prosperity."*
— [Menschlich Miteinander](https://menschlich-miteinander.org/en/)

</div>
