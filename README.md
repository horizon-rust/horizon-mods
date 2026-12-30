# Horizon Mods

The reviewed registry of community and official content for [Horizon](https://github.com/horizon-rust/horizon): mods (`.hmod`), modpacks (`.hpack`), and resource, data, and shader packs.

[Website](https://playhorizon.dev) · [Browse Mods](https://playhorizon.dev/mods) · [Docs](https://playhorizon.dev/docs/) · [Modding Roadmap](https://playhorizon.dev/docs/modding-roadmap) · [Mod Policy](MOD-POLICY.md) · [Contributing](CONTRIBUTING.md) · [Reviewing](REVIEWING.md)

Browse published projects at [playhorizon.dev/mods](https://playhorizon.dev/mods) or in the **Mods** tab of a Horizon launcher instance. The live index is published at `https://horizon-rust.github.io/horizon-mods/index.json`.

## How packages work

Players install through the Horizon launcher, which verifies every reviewed package's SHA-256 and, when the project specifies a minisign key, its signature.

| Kind | Format | Notes |
| --- | --- | --- |
| `mod` | `.hmod` | Content mods and sandboxed WebAssembly mods (Wasm is not a separate catalogue kind) |
| `native-mod` | `.hmod` | Native Rust source packages (`horizon-mod.toml`, root Cargo project, sources, optional resources) built locally by the launcher against the **signed SDK for the exact pinned game build**, host target, side, and Rust toolchain. Native code runs with the player's permissions. |
| `modpack` | `.hpack` | Modpacks referencing current registry packages |
| `resourcepack` / `datapack` / `shaderpack` | `.zip` | Resource, data, and zip shader packs |
| `shader` | `.hshader` | Horizon shader packages |

The launcher does not rebuild a game per mod or choose a nearby build. Registry checks inspect packages without compiling or executing submitted Rust, build scripts, proc macros, or Wasm; reviewers inspect sources and the author's exact-SDK build proof. Registry-built native binaries and combined-game sets are not needed by this launcher.

**Who is responsible.** Except for projects marked **Official** (made by the Horizon project), every project here is made and owned by its own authors, not by the Horizon project or its maintainers. A listing is not an endorsement. See [MOD-POLICY.md](MOD-POLICY.md) for author promises (including ports), accepted licences, cheat rules, and takedowns.

## Making a mod

Start a new code mod (native or WebAssembly `.hmod`) from the official [horizon-mod-template](https://github.com/horizon-rust/horizon-mod-template) (a working Veinminer example on `horizon-mod-api` and the exact-build Mod SDK), or scaffold one with `cargo horizon-mod new`. Full guides live in the [Horizon Docs](https://playhorizon.dev/docs/) and [Horizon Modding Book](https://github.com/horizon-rust/horizon/tree/main/docs/modding/src).

## Submit

Submit a new package or version with a pull request (full contributor checklist in [CONTRIBUTING.md](CONTRIBUTING.md)):

1. Attach the file to a GitHub release of your own repository under the filename used in your entry.
2. Open a pull request adding or updating `mods/<id>.toml` with a new `[[versions]]` record (`version`, `file`, and `sha256` from `sha256sum <file>`), and link the release file URL in the PR description:
   `https://github.com/<owner>/<repo>/releases/download/<tag>/<file>`.

Check your package locally first with the checker for the reviewed engine revision:

```sh
cargo install --locked --git https://github.com/horizon-rust/horizon --rev "$(cat .github/horizon-rev)" cargo-horizon-mod
cargo horizon-mod check target/horizon-mod/my_mod.hmod
```

**Page-only corrections:** open a PR editing metadata without adding a version or uploading a file. No file needs staging; the registry check still runs and a reviewer reads the change. For an active project with an archived ID, even a page edit fails the final owner check if the author is not a recorded owner — a maintainer must verify ownership by hand and every other check must pass on that exact commit.

**What happens on a new-file PR:**

1. `stage.yml` downloads each linked file (up to 3 files per run, 64 MiB each), verifies its name and SHA-256 match a new record, runs the checker, and uploads it to the `staging` prerelease as `<sha256>.<extension>`. If the check failed only because the file was missing, it re-runs once. It reads the PR strictly as data and executes none of it.
2. `check.yml` compares the entry with `main`, verifies package structure, hashes, and signatures, and builds the candidate index without compiling or executing submitted code.
3. A reviewer ([`.github/CODEOWNERS`](.github/CODEOWNERS)) reads the entry, source, and report (native mods also receive a security review) and merges unless a blocking reason in [REVIEWING.md](REVIEWING.md) applies. Bugs receive a comment, not a hold, and reviewers fix small submission issues directly in the PR. Eligible owner updates can skip human review (see [Updates](#updates)).
4. Merging runs `publish.yml`: the file becomes a release and appears on [playhorizon.dev/mods](https://playhorizon.dev/mods) and in the launcher within minutes.

> **Legacy web form:** [playhorizon.dev/mods/submit](https://playhorizon.dev/mods/submit) is legacy. Use a pull request for `.hmod` and `.hshader` files ([#1289](https://github.com/horizon-rust/horizon-mods/issues/1289)). The form still accepts `.hpack` modpacks and `.zip` resource, data, or shader packs.

## Updates

Updates also go through pull requests. Only an entry's `owners` may add versions (with an exception for Horizon's former extras — see [Archived catalogues](#archived-catalogues)). Published files never change; publish a new version instead.

- **Pack auto-merge (`owner-update.yml`):** an owner's update to a live `resourcepack`, `shader` (`.hshader`), or `datapack` entry (not `shaderpack` zips) merges automatically once checks pass, provided the PR author's numeric GitHub ID is in `owner_ids`, only `[[versions]]` records are added to that one live entry with all other fields unchanged, and the project is not revoked. Place a new record **above** any existing record with the same `published` day (same-day ties keep entry order and the launcher picks the first as newest). New projects and page edits always get human review.
- **Native mod auto-merge (`NATIVE_AUTO_MERGE`):** because native mods run with the player's account permissions, an owner's update publishes automatically only when `NATIVE_AUTO_MERGE` is `on` and the whole new package passes the [stricter inspection](CONTRIBUTING.md#updates) (`tools/native-subset`). In `shadow` mode the workflow reports the result and leaves the decision to a reviewer.
- **Why pack auto-merge is safe** (in [horizon](https://github.com/horizon-rust/horizon) at `.github/horizon-rev`):
  The checker reads a resource or data pack's `pack.mcmeta` and paths, so other files in it (`.wasm` or Rust sources included) are accepted but never loaded (a shader pack holding them is refused):
  - kind determines install destination (`resourcepacks/`, `shaderpacks/`, or copied into a world's `datapacks/`: `launcher/src/browser/horizon.rs:830-837`, `launcher/src/datapacks.rs:92-106`);
  - the game loads mods (and thus code) only from `horizon-mods/` and `horizon-native-mods/` (`crates/horizon-mod-package/src/mod_list.rs:16-19`, `crates/horizon-client/src/game/modding/mods/mod.rs:1557-1558`);
  - the file must have its kind's extension (`.zip` or `.hshader`) or the index build refuses it (`crates/horizon-mod-package/src/index.rs:113-120`, `623-627`);
  - an owner update cannot change `kind` (`scripts/owner_update.py`).
- **Signing (optional, recommended):** add your [minisign](https://jedisct1.github.io/minisign/) public key to your entry; every subsequent version must then be signed with it so nobody else can publish an update in your name.

## Staging by hand

Files `stage.yml` does not accept automatically (release links outside the PR description, or more than 3 files) are staged by a maintainer. If automatic staging would exceed 900 files, a maintainer stages after `cleanup.yml` makes room (a GitHub release holds at most 1000 files).

From a trusted checkout of `main` signed in to `gh` as a maintainer:

```sh
git fetch origin main refs/pull/<pr>/head
scripts/stage.sh <pr> "$(git merge-base origin/main <head-sha>)" <head-sha> <link>
```

`scripts/stage.sh` reads the PR strictly as data, runs none of its code, and stages the file once its name and SHA-256 match a version added by the PR. Re-run checks and merge that reviewed head once required checks pass.

## Report & takedowns

- Something wrong with a project? [Report it](../../issues/new?template=report.yml).
- Your work published without permission? [Request a takedown](../../issues/new?template=takedown.yml) (see [MOD-POLICY.md](MOD-POLICY.md)).

Harmful or infringing packages are listed in [`revoked.toml`](revoked.toml): the launcher refuses them and disables installed copies with an explanation.

## Layout

| Path | Purpose |
| --- | --- |
| `mods/<id>.toml` | Project metadata and SHA-256-pinned `[[versions]]` |
| `icons/<id>.png` | Project icon (max 256 KiB) |
| `revoked.toml` | Revoked / taken-down files |
| `.github/workflows/stage.yml` | Stages new PR files into the `staging` prerelease |
| `.github/workflows/check.yml` | Pull request validation and candidate index build |
| `.github/workflows/owner-update.yml` | Auto-merges eligible owner updates after checks pass |
| `.github/workflows/publish.yml` | On merge: creates releases and publishes `index.json` to Pages |
| `.github/workflows/cleanup.yml` | Daily cleanup of unneeded staging files |
| `.github/workflows/checker.yml` | Builds and attests `cargo-horizon-mod` as release `checker@<rev>` when `.github/horizon-rev` changes |
| `archive/native-v1/mods/` | Frozen pre-SDK native project histories (`.hmod`/`.hnmod`) and dependent modpack; never installed or validated as current packages |
| `archive/api-0.1/mods/` | Frozen shader API 0.1 packs and pre-SDK content mods with no readable current version; same rules as `native-v1` |
| `native/<name>/` | Official mod sources and historical projects (nightly fit report prepares review artifacts only for Zoom, FPS Counter, Keystrokes, and Coordinates HUD) |
| `scripts/catalogue.py` | Byte-preserving archival review and historical catalogue generator |
| `scripts/` | Shared workflow scripts |

- **Schema:** see the [registry index reference](https://github.com/horizon-rust/horizon/blob/main/docs/modding/src/reference/registry-index.md).
- **Pinned checker:** checks and publishing use `cargo horizon-mod` from **the exact reviewed 40-character engine commit** in `.github/horizon-rev`, always read from the trusted `main` checkout (never from a PR). Changing the pin is a reviewed commit to `main`; missing, abbreviated, or floating revisions fail closed with no `main` fallback.
- **Archival & deployment:** a live project leaves the index only via a move listed in `.github/archive-moves.txt` on `main`. Deploy `horizon-mod-registry` from the coordinated engine release so it matches the package contract. Validation always uses trusted base scripts — never execute a PR's copy or bypass required checks.

## Archived catalogues (`native-v1` & `api-0.1`)

The original migration introduced `scripts/catalogue.py` and its tests on the trusted base before switching the workflows and catalogue; those bootstrap steps do not apply to ordinary submissions.

**Service compatibility.** Before changing `.github/horizon-rev`, activating a catalogue migration, or deploying the submission service for public use, verify that the matching signed game, SDK, and launcher are published and that real native and Wasm staging, indexing, and install canaries pass. A published Nightly alone is insufficient.

The pre-SDK catalogue is preserved byte-for-byte in `archive/native-v1/mods/` (original owners, signing keys, hashes, signatures, source links, and mixed `.hmod`/`.hnmod` histories). All 136 old native projects and the Atomic Industry modpack (both versions depend on old native bundles) are outside the live index. Shader packs needing shader API 0.1 and pre-SDK content mods are frozen the same way in `archive/api-0.1/mods/`. This is an explicit clean-break incompatibility, **not completed ports**: no `.hnmod` validation/runtime path or transparent legacy fallback remains. Published releases and Git history are never deleted or rewritten, and cleanup preserves archived staging copies.

Publishing generates non-installable historical catalogues (their `catalogue.json` is labelled non-installable, not a runtime index):
- [Historical `native-v1` catalogue](https://horizon-rust.github.io/horizon-mods/archive/native-v1/)
- [Historical `api-0.1` catalogue](https://horizon-rust.github.io/horizon-mods/archive/api-0.1/)

Modpack dependencies in the live index must all refer to live packages; dependent historical packs are archived rather than offered with missing dependencies.

**Archived ID reservation & reactivation:**
- A `mods/<id>.toml` for an archived ID passes the owner check only when opened by an account whose numeric GitHub ID is in the archived entry's `owner_ids` (or the transferred owner ID from `.github/owner-transfers.txt` on `main`). Everything else fails — including archived entries without `owner_ids` and PRs opened by the submission form's bot.
- That owner failure runs last so every other check still executes. A maintainer may admin-merge a reactivation only after verifying ownership by hand and confirming every check except that final owner step is green on the exact reviewed head. (The form service itself checks only live IDs.)
- Owners reactivate a project via a manually reviewed `mods/<id>.toml` with a genuinely new `.hmod` version, preserving `kind`, `owners`, `owner_ids`, and signing key. The one allowed kind change is a legacy `native-mod` returning as a `mod` (content or sandboxed Wasm), which has fewer privileges than native code. The frozen archive entry remains unchanged; review checks the port, its source, and exact-SDK proof alongside normal package/index checks. Consumer-mod ports are not part of this cutover.
- Ownership transfers require evidence that it is the same person (e.g., a deleted account), or — for Horizon's own former extras (`authors = ["Horizon"]`: Zoom, FPS Counter, Coordinates HUD, Keystrokes, Minimap, and Recipes) — transfer to `horizon-rust` via `.github/owner-transfers.txt` on `main`. Because an organization cannot open a PR, anyone may open a PR with a new version of those extras and a maintainer confirms ownership by hand (the submission form refuses them). The entry may keep archived owners until changed, or name the new login and ID together.
- The active official Wasm catalogue includes **Zoom**, **FPS Counter**, **Keystrokes**, and **Coordinates HUD**. The original Minimap and Recipes remain legacy projects — see the [port tracker](https://github.com/horizon-rust/horizon-mods/issues/1214).

## Nightly Wasm rebuild candidates

When the scheduled fit report finds an incompatible official Zoom, FPS Counter, Keystrokes, or Coordinates HUD package, it saves a `wasm-candidates` artifact for 7 days built from reviewed sources in this repository in fresh directories (containing proposed version, SDK pin, lockfile, manifest, checked package, and SHA-256). Missing SDKs or unverified results require manual investigation.

Test candidates in the matching game before submitting a normal registry PR. The workflow has read-only permissions and never signs, stages, or publishes packages.

## Build and publication trust

- The old `native.yml` and `native-compat.yml`, their source-application/check/trace/package tools, and the mutable `native-health` index overlay are retired. There is no scheduled third-party Rust build, shared trusted Actions cache, combined-game publisher, or signing step in this repository (replacing #390; #381 is not revived).
- Trusted validation and publication jobs restore no Actions cache. They use the pinned checker from release `checker@<rev>` only when GitHub's build attestation proves `checker.yml` on `main` built that binary for that exact pin, and otherwise build it from source.
- To avoid inflating player download counts during hourly runs, each publish uploads verified files as a short-lived artifact. Subsequent publish runs and PR checks reuse matching files from the last successful publish run started by this repository itself (push, schedule, or dispatch on `main` — never a PR run), stored outside the checkout, and download the rest. Every byte is rehashed against its entry; anything missing or mismatched is re-downloaded from the original version release or staging. The index builder then verifies package structure, metadata, and author signatures before publishing.
- Existing SDK release signature/provenance authority stays in the engine's protected release workflow; registry packages do not acquire invented signing keys.
- Any future third-party build must run without write/signing credentials and outside any cache scope restored by trusted publishers; only bounded, digest-checked data may cross into a separate publisher, which must never execute uploaded artifacts or scripts. No such build job is enabled.

## Sponsor

<a href="https://coderabbit.link/horizon">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/horizon-rust/horizon/main/docs/media/readme/coderabbit-dark.png">
    <source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/horizon-rust/horizon/main/docs/media/readme/coderabbit-light.png">
    <img src="https://raw.githubusercontent.com/horizon-rust/horizon/main/docs/media/readme/coderabbit-light.png" alt="Code reviews by CodeRabbit" width="260">
  </picture>
</a>
