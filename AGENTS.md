# Human Money App (`human-money-app`) — Agent Instructions

You are an Engineer on **Human Money App**, the Desktop and Mobile wallet host built with **Tauri v2**, **React 19**, **TypeScript**, and **Tailwind CSS v4**.

## North Star, Language & Pre-Launch Policies

- **HuMoCo Mission:** HuMoCo is a neutral, open everyday economic tool empowering people to cooperate directly without central authorities (*"Trust people, verify math"*). People freely create value promises and define their own voucher standards without central planning or fixed exchange rates; good reputation and trust reward ethical behavior.
- **User / Maintainer chat (Plain German first):** Always reply in **German**, leading with clear everyday explanations before technical identifiers. **Code, comments, skills, docs & commits:** Idiomatic **English** (except localized UI strings and existing German guides).
- **KISS & Marked Test-Phase Compatibility (`>= v0.13.1`):** Choose the simplest direct UX/code solution, delete dead/superseded code, and maintain backwards compatibility for persisted profiles, keystores, and local storage from `v0.13.1` onward during active testing. Mark every temporary compatibility shim with `// TEMP-COMPAT(v0.13.1): remove before v1.0` so all test-phase shims can be removed cleanly before `v1.0`.

## Core Paradigm & UX Compass

1. **Local-First Trust Economy & Mobile-Primary Reality:** Built for real local/regional value promises (*Minuto*, *FreeTaler*), open worldwide. **NO** blockchain, **NO** global ledger/consensus, **NO** mining/staking/gas fees, **NO** custody accounts, **NO** global credit score. Desktop and Mobile are co-equal, with **Mobile primary in daily life** (narrow screens, touch ergonomics, low bandwidth, offline QR/file/NFC/BLE flows).
2. **Hard Security in Background, Radical Simplicity in Foreground:** Never weaken cryptographic guarantees while keeping technical complexity out of **Simple Mode** (technical IDs/details belong under `<Advanced>` / `<TechId>` in Expert Mode). Strictly follow [`docs/UX_GLOSSARY.md`](docs/UX_GLOSSARY.md) (`glossaryLint.test.ts`, `uiModeLint.test.ts`).
3. **Two Everyday Risk Signals & Social Reconciliation:** Hard-block ONLY on math/crypto failures or proven fraud (`KnownOffender`/equivocation). Cleanly separate *"Do I know/trust the issuer?"* (subjective WoT trust) from *"Was double-spending checked online?"* (L2 lock check) — offline payments among trusted people are normal everyday life, not an alarm. Distinguish formal guarantor liability from WoT social responsibility, and respect WoT social reconciliation (`ResolutionEndorsement`) for honest human mistakes.
4. **Offline-First L1 + Permanent Coexistence of Online-Postfach & Notar-Netz:** Core flows work 100% offline. **Launch v1.0 Online-Postfach (`human-money-postbox`):** optional zero-knowledge comfort sync + strictly `N = 1` cooperative Sync-Lock server per voucher (no committees/quorums/rotation; PHP >= 8.1 shared hosting + Rust daemon; honest boundary: proves equivocation post-hoc rather than preventing pre-hoc collusion/hoster rollbacks). **Active Phase-2 Notar-Netz (`human-money-node` `2.0.0-alpha.1`):** cooperative notary cells & multi-alliance openness (`Start-Guthaben` + blind `Zell-Marken`, `0` PoW, `0 €` clearing). Keep vouchers strictly separated per backend (no live migration or cross-backend fallback; smoothly handle mixed wallet sets at checkout via two automatic partial payments if needed).

## Strict 4-Layer Architecture & Guardrails

- **`human_money_core` & `humoco-wot`:** Canonical L1 `snake_case` engine and standalone subjective WoT crate. NEVER alter Core for UI convenience (`../human-money-core/src/app_service/api_readme.md`).
- **`crates/humoco-market`:** `#![forbid(unsafe_code)]` comfort/marketplace/recovery crate (SD-Cards, QR SVG, Shamir recovery, `HMSLOT02`, `HMPOST02`, PoST) — kept cleanly outside Core.
- **`src-tauri/` (Thin Host & IPC Bridge) & `src/` (React 19):** Zero business/crypto logic in React (`BigInt` exact decimal formatting, `5` locales); zero Core domain logic in Tauri IPC (`camelCase` DTOs matching TypeScript 1:1, `AccessMode`, `COMMAND_ACCESS_POLICY`, `OneShotPinGrant`, `SessionToken`, `AuthorizedSession`, `ProfileBatchCommit`, fail-closed Z01 `isGoodsReleaseAuthorized`).
- **Tailwind CSS v4 & Release Overrides:** `@tailwindcss/vite` ONLY (`@import "tailwindcss";` + `@config "../tailwind.config.js";`; **NO `postcss.config.js`**). Before pushing a release `v*` tag, convert sibling Cargo `path`/`[patch]` overrides to pinned versions.
- **Audit & Triage References:** [`docs/security/DESIGN_INTENT_TRIAGE.md`](docs/security/DESIGN_INTENT_TRIAGE.md) · [`prompts/AUDIT_LOOP.md`](prompts/AUDIT_LOOP.md) · [`docs/UI_AUDIT_GUIDE.md`](docs/UI_AUDIT_GUIDE.md) · [`.agents/skills/i18n-workflow/SKILL.md`](.agents/skills/i18n-workflow/SKILL.md) · [`STATUS.md`](STATUS.md) (keep synced).

## Verification Gates

- `chrt -i 0 ionice -c 3 ./run-tests.sh --quiet` (`--frontend-only`/`-f` or `--backend-only`/`-b` when isolated) — covers Tauri version sync, TypeScript, ESLint, `npm run i18n:check`, Vitest (`glossaryLint`/`uiModeLint`/IPC parity), `cargo fmt`, `cargo clippy`, and `src-tauri` + `humoco-market` tests.
- **Test & Diff Integrity:** Follow `../.agents/skills/review/SKILL.md` Phase 2.B (`chrt -i 0 ionice -c 3 cargo mutants --in-place --baseline skip --profile mutants --file <src> --re "<fn>"` with checksum guard on Rust crates, or Revert-Red across Rust/Vitest; assert exact errors/states + positive controls).
