"""Rebuild published Wasm mods for one Mod SDK and prove whether they load, old and new, in that game.

  rebuild_wasm.py <registry checkout> <sdk commit> <out> [--mods a,b] [--refs refs.toml] [--jobs N]
                  [--tool cargo-horizon-mod] [--game <unpacked release>] [--resources <dir>]
                  [--no-build] [--no-load]

Runs each author's build scripts and each mod's code. Use a throwaway machine that holds no secrets
(a Blacksmith testbox), never CI with a token and never a maintainer's computer. It publishes nothing.

Without --mods it takes every Wasm mod whose newest version was built for another SDK. A mod's source
is the entry's `source` at the tag or commit that has the published version; refs.toml (`id = "rev"`)
overrides that, and `<refs dir>/patches/<id>.patch` is applied before the build. Each gets the next
patch version the entry doesn't list and the source hasn't tagged. <out>/report.md and report.json hold the table, <out>/<id>/ the package, the source
diff and the logs.

--tool: a cargo-horizon-mod new enough for `fits` to judge Wasm transports (horizon#25820); without it,
`cargo` must find one. "Loads" starts the released game built from <sdk> with that one mod on and enters a
world; without --game (the release folder) and --resources (what its horizon-prepare wrote) it downloads
the Nightly, Java and Minecraft into <out>/game. --no-load skips it. Needs a Vulkan driver (mesa lavapipe
will do), a display or xvfb-run, and a hard stack limit of 144 MiB or more (`sudo prlimit --pid $$ --stack=unlimited`).
"""
import argparse
import concurrent.futures
import hashlib
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tomllib
import urllib.request
import zipfile

ID = re.compile(r"[a-z0-9_]{1,64}")
BUILD = re.compile(r"[0-9a-f]{40}")


def sh(args, cwd=None, env=None, log=None, timeout=1800):
    """Run, append to `log`, return (exit code, output)."""
    try:
        done = subprocess.run([str(a) for a in args], cwd=cwd, env=env, text=True, errors="replace",
                              stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=timeout)
        code, out = done.returncode, done.stdout
    except subprocess.TimeoutExpired as error:
        partial = error.stdout or b""
        code, out = 124, (partial.decode(errors="replace") if isinstance(partial, bytes) else partial) + "\ntimed out\n"
    if log:
        with open(log, "a") as f:
            f.write("$ " + " ".join(str(a) for a in args) + "\n" + out)
    return code, out


def clean_env(home, **more):
    """No token of the caller reaches a build script or a mod."""
    keep = ("PATH", "RUSTUP_HOME", "LANG", "DISPLAY")
    env = {k: os.environ[k] for k in keep if k in os.environ}
    env.setdefault("RUSTUP_HOME", str(pathlib.Path.home() / ".rustup"))
    env.update(HOME=str(home), HORIZON_HOME=str(home / "horizon"), XDG_DATA_HOME=str(home / "data"),
               XDG_CONFIG_HOME=str(home / "config"), XDG_CACHE_HOME=str(home / "cache"), **more)
    return env


def read_package(path):
    """(manifest, SDK the package was made for) of a Wasm package, or None for a content-only one."""
    with zipfile.ZipFile(path) as z:
        manifest = tomllib.loads(z.read("horizon-mod.toml").decode("utf-8-sig"))
        if "wasm" not in manifest and "mod.wasm" not in z.namelist():
            return None
        uses = json.loads(z.read("uses.json")) if "uses.json" in z.namelist() else {}
        return manifest, uses.get("made_for", "")


def published(checkout, mod, out):
    """The newest version record of a `kind = "mod"` entry and its verified package."""
    entry = tomllib.loads((checkout / "mods" / f"{mod}.toml").read_text())
    version = entry["versions"][0]
    repo = entry.get("repo") or ""
    url = version.get("url") or (
        f"https://github.com/horizon-rust/horizon-mods/releases/download/{mod}-{version['version']}/{version['file']}")
    path = out / "published" / f"{mod}.hmod"
    if not path.is_file():
        path.parent.mkdir(parents=True, exist_ok=True)
        code, text = sh(["curl", "-sSfL", "--retry", "5", "--retry-all-errors", "--connect-timeout", "20", "-o", path, url])
        if code:
            raise RuntimeError(f"{mod}: download failed ({repo}): {text.strip()[-200:]}")
    if hashlib.sha256(path.read_bytes()).hexdigest() != version["sha256"]:
        raise RuntimeError(f"{mod}: published file is not the entry's sha256")
    return entry, version, path


def next_version(version, taken):
    """The version with its last number raised until the entry does not list it."""
    head, number, tail = re.fullmatch(r"(.*?)(\d+)(\D*)", version).groups()
    number = int(number) + 1
    while f"{head}{number}{tail}" in taken:
        number += 1
    return f"{head}{number}{tail}"


def set_version(path, old, new, table):
    """Raise `version = "old"` in one TOML table ('' is the top level) and nowhere else."""
    lines, current, changed = path.read_text().splitlines(keepends=True), "", 0
    for i, line in enumerate(lines):
        header = re.match(r"\s*\[+([^\]]+)\]+", line)
        if header:
            current = header.group(1).strip()
        elif current == table and re.match(rf'\s*version\s*=\s*"{re.escape(old)}"', line):
            lines[i] = line.replace(f'"{old}"', f'"{new}"', 1)
            changed += 1
    path.write_text("".join(lines))
    return changed


def git(repo, *args):
    return sh(["git", "-c", "core.hooksPath=/dev/null", "-C", repo, *args])[1].strip()


def project_dir(repo, rev, mod):
    """(folder of the manifest with this id, its version) at `rev`."""
    for name in git(repo, "ls-tree", "-r", "--name-only", rev).splitlines():
        if pathlib.PurePosixPath(name).name != "horizon-mod.toml":
            continue
        try:
            manifest = tomllib.loads(git(repo, "show", f"{rev}:{name}").lstrip("\ufeff"))
        except tomllib.TOMLDecodeError:
            continue
        if manifest.get("id") == mod:
            return str(pathlib.PurePosixPath(name).parent), manifest.get("version")
    return None


def find_source(repo, mod, version, wanted):
    """The commit to build: the given rev, else a tag naming the published version, else the newest
    commit whose manifest has it."""
    tags = [t for t in git(repo, "tag").split() if version in t]
    newest = git(repo, "log", "--all", "--format=%H").split()[:200]
    for rev in [wanted] if wanted else [*tags, *newest]:
        found = project_dir(repo, rev, mod)
        if found and (wanted or found[1] == version):
            return git(repo, "rev-parse", f"{rev}^{{commit}}"), found[0]
    raise RuntimeError(f"no commit of the source has {mod} {version}")


def pin(cargo, sdk):
    """Write the SDK pin by hand: `update` needs the old SDK to report what changed, and most are gone."""
    text = cargo.read_text()
    table = re.search(r'(?m)^\[package\.metadata\.horizon\]\s*$', text)
    if not table:
        cargo.write_text(f'{text.rstrip()}\n\n[package.metadata.horizon]\nsdk = "{sdk}"\n')
        return
    head, tail = text[:table.end()], text[table.end():]
    tail, changed = re.subn(r'(?m)^(sdk\s*=\s*)"[^"]*"', rf'\g<1>"{sdk}"', tail, count=1)
    cargo.write_text(head + (tail if changed else f'\nsdk = "{sdk}"' + tail))


def rebuild(job, args, row):
    mod, entry, version = job["id"], job["entry"], job["version"]
    out = args.out / mod
    out.mkdir(parents=True, exist_ok=True)
    log = out / "build.log"
    log.unlink(missing_ok=True)
    repo = args.out / "work" / mod / "repo"
    shutil.rmtree(repo.parent, ignore_errors=True)
    repo.parent.mkdir(parents=True)
    url = entry["source"].split("/tree/")[0]
    # Its own CARGO_HOME: the machine's cargo settings and caches stay out of the authors' builds.
    env = clean_env(repo.parent / "home", GIT_TERMINAL_PROMPT="0", CARGO_HOME=str(args.out / "cargo"))
    code, text = sh(["git", "clone", "-q", url, repo], env=env, log=log)
    if code:
        raise RuntimeError(f"cannot clone {url}")
    old = version["version"]
    rev, folder = find_source(repo, mod, old, args.refs.get(mod))
    row.update(source=url, commit=rev)
    git(repo, "checkout", "-q", "-f", rev)
    work = repo / folder
    patch = args.patches / f"{mod}.patch"
    if patch.is_file():
        code, text = sh(["git", "-C", repo, "apply", "--whitespace=nowarn", patch.resolve()], log=log)
        if code:
            raise RuntimeError(f"patch does not apply: {text.strip()[-200:]}")
    # Nor a number the author has tagged and not submitted here: it is another build.
    tagged = {re.sub(r"^\D+", "", t) for t in git(repo, "tag").split()}
    new = next_version(old, {v["version"] for v in entry["versions"]} | tagged)
    built_version = project_dir(repo, rev, mod)[1]
    if not set_version(work / "horizon-mod.toml", built_version, new, ""):
        raise RuntimeError("no version line in horizon-mod.toml")
    if (work / "Cargo.toml").is_file():
        set_version(work / "Cargo.toml", built_version, new, "package")
    tool = [args.tool, "horizon-mod"] if args.tool else ["cargo", "horizon-mod"]

    def step(*command):
        code, text = sh([*tool, *command], cwd=work, env=env, log=log)
        if code:
            errors = [l for l in text.splitlines() if l.startswith(("error", "Error"))]
            raise RuntimeError(f"{command[0]} failed: {(errors or text.strip().splitlines() or ['?'])[0][:200]}")

    try:
        step("update", "--horizon", args.sdk)
    except RuntimeError as error:
        if not re.search(r"no signed SDK|no \[package\.metadata\.horizon\] sdk", str(error)):
            raise
        pin(work / "Cargo.toml", args.sdk)
    step("build", "--wasm")
    found = sorted(work.glob("target/horizon-mod/*.hmod")) or sorted(repo.glob("**/target/horizon-mod/*.hmod"))
    package = next((p for p in found if p.stem == mod), None)
    if not package:
        raise RuntimeError(f"build made no {mod}.hmod: {[p.name for p in found]}")
    step("check", str(package), "--kind", "mod")
    step("fits", str(package), "--build", args.sdk)
    manifest, made_for = read_package(package)
    if (manifest["id"], manifest["version"], made_for) != (mod, new, args.sdk):
        raise RuntimeError(f"wrong package: {manifest['id']} {manifest['version']} for {made_for}")
    final = out / f"{mod}.hmod"
    shutil.copyfile(package, final)
    (out / "source.diff").write_text(git(repo, "diff") + "\n")
    row.update(new_version=new, sha256=hashlib.sha256(final.read_bytes()).hexdigest())
    shutil.rmtree(repo.parent, ignore_errors=True)  # the target folders are large
    return final


def load(args, mod, package, label):
    """Start the game with only this mod on, in a fresh world. (loads?, why not)"""
    run = args.out / "load" / f"{mod}-{label}"
    shutil.rmtree(run, ignore_errors=True)
    game, home = run / "game", run / "home"
    (game / "horizon-mods").mkdir(parents=True)
    home.mkdir()
    shutil.copyfile(package, game / "horizon-mods" / f"{mod}.hmod")
    (game / "horizon-mods.txt").write_text(f"mod.{mod}:true\n")
    env = clean_env(home, HORIZON_NO_AUDIO="1", HORIZON_TELEMETRY_URL="off")
    virtual = [] if env.get("DISPLAY") else ["xvfb-run", "-a"]
    code, text = sh([*virtual, args.game / "horizon-client", "--resources", args.resources, "--game-dir", game,
                     "--offscreen", "--test-terrain", "--creative", "--world", "load", "--render-distance", "2",
                     "--world-frames", "100"], cwd=game, env=env, log=run / "game.log", timeout=600)
    refused = re.findall(rf"wasm mod {mod} (refused: .*|stopped.*)", text)
    if refused:
        return False, refused[0].removeprefix("refused: ")
    loaded = re.search(r"wasm mods loaded \((\d+)", text)
    if code or not loaded or loaded.group(1) == "0":
        return None, f"the game did not report it (exit {code})"
    return True, ""


def fetch(url, path, sha1=None, sha256=None):
    """`url` at `path`, checked when the digest is known."""
    def good():
        if not path.is_file():
            return False
        want, make = (sha1, hashlib.sha1) if sha1 else (sha256, hashlib.sha256)
        return not want or make(path.read_bytes()).hexdigest() == want

    if not good():
        path.parent.mkdir(parents=True, exist_ok=True)
        code, text = sh(["curl", "-sSfL", "--retry", "5", "--retry-all-errors", "--connect-timeout", "20", "-o", path, url])
        if code or not good():
            raise RuntimeError(f"download of {url} failed: {text.strip()[-200:]}")
    return path


def get_json(url):
    with urllib.request.urlopen(url, timeout=60) as r:
        return json.load(r)


def prepare_game(sdk, root):
    """The released game built from `sdk` and its resources, prepared from Mojang's own downloads as
    the launcher does (a throwaway machine only: these files are never committed, cached or uploaded)."""
    release = next((r for r in get_json("https://api.github.com/repos/horizon-rust/horizon/releases?per_page=60")
                    if r["name"].startswith("Nightly") and r["name"].endswith(sdk[:7])), None)
    if not release:
        raise RuntimeError(f"no Nightly release names {sdk[:7]}: pass --game and --resources")
    assets = {a["name"]: a["browser_download_url"] for a in release["assets"]}
    sums = fetch(assets["SHA256SUMS"], root / "SHA256SUMS").read_text().split()
    name = "horizon-linux-x86_64.tar.gz"
    archive = fetch(assets[name], root / name, sha256=sums[sums.index(name) - 1])
    game = root / "horizon-linux-x86_64"
    shutil.unpack_archive(archive, root, filter="data")
    minecraft = root / "minecraft"
    wanted = json.loads((game / "research-lock.json").read_text())["minecraft"]["version"]
    manifest = get_json("https://piston-meta.mojang.com/mc/game/version_manifest_v2.json")
    listed = next(v for v in manifest["versions"] if v["id"] == wanted)
    version = fetch(listed["url"], minecraft / "versions" / wanted / f"{wanted}.json", sha1=listed["sha1"])
    version = json.loads(version.read_text())
    downloads = version["downloads"]
    fetch(downloads["client"]["url"], minecraft / "versions" / wanted / f"{wanted}.jar", sha1=downloads["client"]["sha1"])
    server = fetch(downloads["server"]["url"], root / "server.jar", sha1=downloads["server"]["sha1"])
    files = [(a["url"], minecraft / "libraries" / a["path"], a["sha1"])
             for lib in version["libraries"] if (a := lib.get("downloads", {}).get("artifact"))]
    index = version["assetIndex"]
    index_path = fetch(index["url"], minecraft / "assets" / "indexes" / f"{index['id']}.json", sha1=index["sha1"])
    files += [(f"https://resources.download.minecraft.net/{o['hash'][:2]}/{o['hash']}",
               minecraft / "assets" / "objects" / o["hash"][:2] / o["hash"], o["hash"])
              for o in json.loads(index_path.read_text())["objects"].values()]
    with concurrent.futures.ThreadPoolExecutor(16) as pool:
        list(pool.map(lambda f: fetch(*f), files))
    jdk = root / "jdk"
    if not jdk.is_dir():
        major = version["javaVersion"]["majorVersion"]
        tar = fetch(f"https://api.adoptium.net/v3/binary/latest/{major}/ga/linux/x64/jdk/hotspot/normal/eclipse",
                    root / "jdk.tar.gz")
        shutil.unpack_archive(tar, root / "jdk.tmp", filter="tar")
        next((root / "jdk.tmp").iterdir()).rename(jdk)
    resources = root / "resources"
    env = clean_env(root / "home", JAVA_HOME=str(jdk))
    code, text = sh([game / "horizon-prepare", "--prepare", "--server-jar", server, "--minecraft-dir", minecraft,
                     "--root", game, "--output", resources], env=env, log=root / "prepare.log", timeout=3600)
    if code:
        raise RuntimeError(f"horizon-prepare failed: {text.strip()[-600:]}")
    return game, resources


def table(rows, sdk):
    def yes(value):
        return {True: "yes", False: "no", None: "?"}[value]

    out = [f"# Wasm mods on SDK `{sdk[:10]}`", "",
           "| Mod | Downloads | Version | Loads before | New | Loads after | Note |",
           "| --- | ---: | --- | --- | --- | --- | --- |"]
    for r in sorted(rows, key=lambda r: -r["downloads"]):
        note = (r.get("error") or r.get("after_why") or r.get("before_why") or "").replace("|", "\\|")
        out.append(f"| `{r['id']}` | {r['downloads']} | {r['version']} | {yes(r.get('before'))} | "
                   f"{r.get('new_version', '-')} | {yes(r.get('after')) if r.get('new_version') else '-'} | {note[:200]} |")
    return "\n".join(out) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("checkout", type=pathlib.Path)
    parser.add_argument("sdk")
    parser.add_argument("out", type=pathlib.Path)
    parser.add_argument("--mods")
    parser.add_argument("--refs", type=pathlib.Path)
    parser.add_argument("--jobs", type=int, default=6)
    parser.add_argument("--tool", type=pathlib.Path)
    parser.add_argument("--game", type=pathlib.Path)
    parser.add_argument("--resources", type=pathlib.Path)
    parser.add_argument("--no-build", action="store_true")
    parser.add_argument("--no-load", action="store_true")
    args = parser.parse_args()
    if not BUILD.fullmatch(args.sdk):
        sys.exit(f"{args.sdk!r} is not a full commit")
    args.out = args.out.resolve()
    # Cargo reads .cargo/config.toml from every parent folder: a build under one would take its settings.
    stray = [p for d in [args.out, *args.out.parents] for p in (d / ".cargo").glob("config*")]
    if stray and not args.no_build:
        sys.exit(f"{stray[0]} would configure the authors' builds: pick an <out> outside that folder")
    args.tool, args.game, args.resources = (p and p.resolve() for p in (args.tool, args.game, args.resources))
    args.patches = (args.refs.parent / "patches") if args.refs else pathlib.Path("/nonexistent")
    args.refs = tomllib.loads(args.refs.read_text()) if args.refs else {}
    wanted = args.mods.split(",") if args.mods else sorted(
        p.stem for p in (args.checkout / "mods").glob("*.toml") if tomllib.loads(p.read_text()).get("kind") == "mod")
    downloads = {}
    try:
        with urllib.request.urlopen("https://horizon-rust.github.io/horizon-mods/index.json", timeout=60) as r:
            downloads = {p["id"]: p.get("downloads", 0) for p in json.load(r)["projects"]}
    except OSError as error:
        print(f"no download counts: {error}", file=sys.stderr)

    jobs = []
    for mod in wanted:
        if not ID.fullmatch(mod):
            sys.exit(f"bad id {mod!r}")
        entry, version, path = published(args.checkout, mod, args.out)
        package = read_package(path)
        if not package or (not args.mods and package[1] == args.sdk):
            continue
        jobs.append({"id": mod, "entry": entry, "version": version, "published": path})
    rows = {j["id"]: {"id": j["id"], "downloads": downloads.get(j["id"], 0), "version": j["version"]["version"],
                      "owners": j["entry"]["owners"], "license": j["entry"].get("license", "")} for j in jobs}
    print(f"{len(jobs)} Wasm mods", flush=True)

    def build(job):
        row = rows[job["id"]]
        try:
            job["package"] = rebuild(job, args, row)
            print(f"built {job['id']}", flush=True)
        except (OSError, RuntimeError, ValueError, zipfile.BadZipFile) as error:
            row["error"] = str(error)
            print(f"{job['id']}: {error}", flush=True)

    if not args.no_build:
        # The first build installs the SDK's toolchain: alone, so parallel ones don't install it together.
        for job in jobs[:1]:
            build(job)
        with concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
            list(pool.map(build, jobs[1:]))
    if not args.no_load and not (args.game and args.resources):
        args.game, args.resources = prepare_game(args.sdk, args.out / "game")
    if not args.no_load:
        def check(job):
            row = rows[job["id"]]
            row["before"], row["before_why"] = load(args, job["id"], job["published"], "before")
            if "package" in job:
                row["after"], row["after_why"] = load(args, job["id"], job["package"], "after")
            print(f"loaded {job['id']}: {row.get('before')} -> {row.get('after')}", flush=True)

        # One game at a time: a software renderer already takes every core.
        for job in jobs:
            check(job)
    args.out.mkdir(parents=True, exist_ok=True)
    (args.out / "report.json").write_text(json.dumps({"sdk": args.sdk, "mods": rows}, indent=1) + "\n")
    (args.out / "report.md").write_text(table(rows.values(), args.sdk))
    print((args.out / "report.md").read_text())


if __name__ == "__main__":
    main()
