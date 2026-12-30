# Contributing to Horizon Mods

Guide for submitting, updating, and maintaining packages in [horizon-rust/horizon-mods](https://github.com/horizon-rust/horizon-mods). Read [MOD-POLICY.md](MOD-POLICY.md) before submitting; reviewers follow [REVIEWING.md](REVIEWING.md).

## Making a mod

Start a new code mod (native or WebAssembly `.hmod`) from the official [horizon-mod-template](https://github.com/horizon-rust/horizon-mod-template) (a working Veinminer example on `horizon-mod-api` and the exact-build Mod SDK), or scaffold one with `cargo horizon-mod new`. Full guides live in the [Horizon Docs](https://playhorizon.dev/docs/) and [Horizon Modding Book](https://github.com/horizon-rust/horizon/tree/main/docs/modding/src).

## Submit

Submit a new package or version with a pull request:

1. Verify your package locally with the checker for the reviewed engine revision:
   ```sh
   cargo install --locked --git https://github.com/horizon-rust/horizon --rev "$(cat .github/horizon-rev)" cargo-horizon-mod
   cargo horizon-mod check target/horizon-mod/my_mod.hmod
   ```
2. Attach the file to a GitHub release of your own repository under the filename your entry gives it.
3. Open a pull request adding or updating `mods/<id>.toml` with a new `[[versions]]` record (`version`, `file`, and `sha256` from `sha256sum <file>`), and link the release file in the PR description:
   `https://github.com/<owner>/<repo>/releases/download/<tag>/<file>`.

Accepted kinds include content/Wasm mods (`mod`), native source mods (`native-mod`), modpacks of current registry mods (`modpack`), resource/data packs (`resourcepack`, `datapack`), and shader packs (`shader`, `shaderpack`) supported by the checker.

**Page-only corrections:** open a PR editing metadata without adding a version or uploading a file. No file needs staging; the registry check still runs and a reviewer reads the change. For an active project with an archived ID, even a page edit fails the final owner check if the author is not a recorded owner — a maintainer must verify ownership by hand and every other check must pass on that exact commit.

**What happens next:**

1. `stage.yml` downloads each linked file (up to 3 files per run, 64 MiB each), verifies its name and SHA-256 match a new record, runs the checker on it, and puts it in the `staging` prerelease as `<sha256>.<extension>`. If the check failed because the file was missing, it re-runs once. It reads the PR strictly as data and runs none of it.
2. `check.yml` compares the entry with `main`, verifies package structure, hashes, and signatures, and builds the candidate index without compiling or executing submitted code. Its report and candidate index appear in the PR.
3. A reviewer ([`.github/CODEOWNERS`](.github/CODEOWNERS)) reads the entry, source, and report (a native mod's source also gets a security review) and merges unless one of the blocking reasons in [REVIEWING.md](REVIEWING.md) applies. Bugs get a comment, not a hold, and small submission issues are fixed by the reviewer directly in the PR. Eligible owner updates can skip this step (see [Updates](#updates)).
4. Merging publishes it: the file becomes a release and the project appears on [playhorizon.dev/mods](https://playhorizon.dev/mods) and in the launcher within minutes.

> **Legacy web form:** [playhorizon.dev/mods/submit](https://playhorizon.dev/mods/submit) is legacy. Use a pull request for `.hmod` and `.hshader` files ([#1289](https://github.com/horizon-rust/horizon-mods/issues/1289)). The form still accepts `.hpack` modpacks and `.zip` resource, data, or shader packs.

## Updates

Updates use the same pull request workflow. Only an entry's `owners` can add versions (with an exception for Horizon's former extras — see [Archived catalogues](README.md#archived-catalogues-native-v1--api-01)). A published file never changes: publish a new version instead.

Apart from the two owner-update exceptions below, every mod version (native or not) is reviewed by a person — native mod code runs with the player's account permissions:

### Pack auto-merge (`owner-update.yml`)

An owner's update of a `kind = "resourcepack"`, `"shader"` (`.hshader`), or `"datapack"` entry publishes without a reviewer once its checks pass (`owner-update.yml`); a `"shaderpack"` (`.zip`) is always reviewed. Requirements:
- the PR is opened by an account in the entry's `owner_ids`;
- it only adds `[[versions]]` records to that one live entry, leaving every other field unchanged;
- the project is not taken down.

Place a new record **above** any record with the same `published` day: the index keeps a same-day tie in entry order, and the launcher takes the first as the newest. New projects and page changes always receive human review.

The checker reads a resource or data pack's `pack.mcmeta` and paths, so other files in it (`.wasm` or Rust sources included) are accepted but never loaded (a shader pack holding them is refused). In [horizon](https://github.com/horizon-rust/horizon) at `.github/horizon-rev`:
- the kind decides where the launcher installs the file: `resourcepacks/`, `shaderpacks/`, or the zip copied into a world's `datapacks/` (`launcher/src/browser/horizon.rs:830-837`, `launcher/src/datapacks.rs:92-106`);
- the game loads mods (and thus code) only from `horizon-mods/` and `horizon-native-mods/` (`crates/horizon-mod-package/src/mod_list.rs:16-19`, `crates/horizon-client/src/game/modding/mods/mod.rs:1557-1558`);
- the file must have its kind's extension (`.zip` or `.hshader`) or the index build refuses it (`crates/horizon-mod-package/src/index.rs:113-120`, `623-627`);
- an owner update cannot change the kind (`scripts/owner_update.py`).

### Native mod auto-merge (`NATIVE_AUTO_MERGE`)

An owner's update of a native mod can publish without a reviewer **only** while the repository variable `NATIVE_AUTO_MERGE` is `on` and once its whole new package passes `tools/native-subset` (`owner-update.yml`, `scripts/owner_update.py`):
- the inspection builds `tools/native-subset` from `main` and reads the package in a step that receives no token;
- it accepts no `unsafe` code, no file, network, or process access, and no new build inputs;
- `shadow` mode runs the inspection and reports the result without merging;
- anything refused by the inspection — and every native update while `NATIVE_AUTO_MERGE` is unset or set to anything other than `on` — waits for a reviewer.

### Signing (optional, recommended)

Add your [minisign](https://jedisct1.github.io/minisign/) public key to your entry. Every subsequent version must then be signed with it, preventing anyone else from publishing an update in your name.

## Staging by hand

A file `stage.yml` does not accept automatically (a GitHub release download linked outside the PR description, or more than 3 files) is staged by a maintainer. If automatic staging would exceed 900 files, a maintainer stages it after `cleanup.yml` makes room (a release holds at most 1000 files).

From a trusted checkout of `main`, signed in to `gh` as a maintainer:

```sh
git fetch origin main refs/pull/<pull-request>/head
scripts/stage.sh <pull-request> "$(git merge-base origin/main <head-sha>)" <head-sha> <link>
```

The script reads the PR strictly as data and runs none of its code; it stages the file once its name and SHA-256 match a version added by the PR. Re-run checks and merge that reviewed head once required checks pass.

## Report

Something wrong with a project? [Report it](../../issues/new?template=report.yml). Your work published without your permission? [Ask for a takedown](../../issues/new?template=takedown.yml) ([MOD-POLICY.md](MOD-POLICY.md)). Harmful or infringing projects are listed in [`revoked.toml`](revoked.toml): the launcher refuses them and disables installed copies, telling players why.

## Layout & contracts

See [README.md](README.md#layout) for the repository file and workflow table.

- **Entry & index schema:** [registry index reference](https://github.com/horizon-rust/horizon/blob/main/docs/modding/src/reference/registry-index.md).
- **Engine pin:** checks and publishing use `cargo horizon-mod` from **the exact reviewed 40-character engine commit** in `.github/horizon-rev`, read from the trusted `main` checkout (never from a PR) so fork PRs get the same tool. Changing the pin is a reviewed commit to `main`; missing, abbreviated, or floating revisions fail closed with no `main` fallback.
- **Archival & service deployment:** a live project leaves the index only by a move listed in `.github/archive-moves.txt` on `main`. Deploy `horizon-mod-registry` from the coordinated engine release so it matches the current package contract. Validation always uses trusted base scripts; never execute a PR's copy or bypass required checks.
- **Live index:** `https://horizon-rust.github.io/horizon-mods/index.json`.
