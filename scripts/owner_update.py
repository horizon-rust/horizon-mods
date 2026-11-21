#!/usr/bin/env python3
"""Decides whether a pull request is an owner's update of a resource pack, shader pack or data pack, which merges
without a reviewer, or of a native mod, which may once its packages pass tools/native-subset. Run by
.github/workflows/owner-update.yml when `check` succeeds, from main: never the pull request's copy. The pull request
is read through the API and as git objects, as data.

It is one when all of these hold:
  a. it is open into main at the head whose `check` just succeeded, and the `check` check run on that head is a
     success;
  b. it changes exactly one file from where it leaves main: a modified mods/<id>.toml (live, a regular file), and
     that entry is the same on main now;
  c. the head's entry is that entry with one or more [[versions]] records added, every other value unchanged, and
     no new record is below one with the same `published` day;
  d. its kind is resourcepack, shader or datapack, and each new file has its kind's extension: extra files in them
     are accepted but never loaded (README, "Updates"); or native-mod, see below; every other mod keeps a reviewer;
  e. GitHub's numeric id of whoever opened it is in the entry's owner_ids (never a login or the description);
  f. the id is not in revoked.toml. When the entry has a key, each new version has a signature (the check verified
     it).
A native mod's update also needs, while the repository variable NATIVE_AUTO_MERGE is `shadow` or `on` (unset or
anything else is `off`, and every native update waits for a reviewer):
  g. exactly one new record, a .hmod, whose `published` day is the newest: it lists first;
  h. the opener's id in .github/auto-merge-owners.txt on main as well, and the mod's id in neither
     .github/owner-transfers.txt nor revoked.toml;
  i. a horizon-rust/horizon SDK release (tag `sdk-<commit>`) to check the package's `horizon` pin against.
The workflow's `inspect` job then checks the whole new package against the previous release with tools/native-subset;
`merge` merges only when that passes and NATIVE_AUTO_MERGE is `on`.

Then it writes `pr`, `sha`, `kind`, `id` and the blobs it read on main (`entry`: mods/<id>.toml, `revoked`:
revoked.toml) to $GITHUB_OUTPUT, so the merge can make sure main still has them; for a native mod also `native`,
`version`, both packages' URLs and SHA-256s, `pins` (each SDK release's commit and its horizon-mixins revision) and
the blobs of the two lists (`owners`, `transfers`). Anything else: the reason, and the pull request waits for a
reviewer as before. Its output holds the pull request's text, so the runner reads no workflow command from it.

`owner_update.py replay` (workflow_dispatch) reads pull requests (REPLAY_PRS, else every open one) and merge commits
on main (REPLAY_COMMITS) the same way, merges nothing, and writes the native pairs it finds as `pairs` (JSON) and
`pins` for the replay's package check.

Environment: GH_TOKEN (read), GH_REPO, NATIVE_AUTO_MERGE, and the check's workflow run: HEAD_SHA, HEAD_REPO,
HEAD_BRANCH, RUN_EVENT, RUN_PATH. Needs git and python3 3.11+.
"""
import base64
import json
import os
import re
import secrets
import subprocess
import sys
import tomllib

NATIVE = "native-mod"
KINDS = {"resourcepack": "a resource pack", "shader": "a shader pack", "datapack": "a data pack",
         NATIVE: "a native mod"}
# The index build that `check` runs refuses other extensions too; checked here as well since no reviewer follows.
EXTENSIONS = {"resourcepack": ".zip", "shader": ".hshader", "datapack": ".zip", NATIVE: ".hmod"}
ENTRY = re.compile(r"mods/([a-z0-9_]{1,64})\.toml")
SHA = re.compile(r"[0-9a-f]{40}")
SHA256 = re.compile(r"[0-9a-f]{64}")
DAY = re.compile(r"[0-9]{4}-[0-9]{2}-[0-9]{2}")
# The same shapes scripts/fetch.sh accepts: they go into release URLs.
VERSION = re.compile(r"[A-Za-z0-9][A-Za-z0-9._-]{0,63}")
FILE = re.compile(r"[A-Za-z0-9_+-][A-Za-z0-9._+-]{0,127}")
MODES = ("off", "shadow", "on")
OWNERS = ".github/auto-merge-owners.txt"
TRANSFERS = ".github/owner-transfers.txt"
ENGINE = "horizon-rust/horizon"
SDK_TAG = re.compile(r"sdk-([0-9a-f]{40})")
# The horizon-mixins revision an engine commit builds: crates/horizon-mod-package/src/mixins_tool.rs's REV.
MIXINS_TOOL = "crates/horizon-mod-package/src/mixins_tool.rs"
MIXINS_REV = re.compile(r'^pub const REV: &str = "([0-9a-f]{40})";$', re.M)
# The newest SDK releases read: a pin older than these waits for a reviewer.
MAX_SDK_RELEASES = 30


class Refused(Exception):
    pass


def same(a, b):
    """Equal values of the same types all the way down: in Python 1 == 1.0 == True."""
    if type(a) is not type(b):
        return False
    if isinstance(a, dict):
        return a.keys() == b.keys() and all(same(a[k], b[k]) for k in a)
    if isinstance(a, list):
        return len(a) == len(b) and all(same(x, y) for x, y in zip(a, b))
    return a == b


def parse(text, where):
    try:
        return tomllib.loads(text.decode("utf-8"))
    except (UnicodeDecodeError, tomllib.TOMLDecodeError) as e:
        raise Refused(f"{where} doesn't parse: {e}")


def mode(value):
    """NATIVE_AUTO_MERGE: `off` unless exactly `shadow` or `on`."""
    return value if value in MODES else "off"


def vouched(text):
    """The numeric ids in .github/auto-merge-owners.txt: one a line, `#` starts a comment. A line that is anything
    else refuses every native update, rather than guessing."""
    ids = set()
    for n, line in enumerate(text.decode("utf-8", "replace").splitlines(), 1):
        line = line.split("#", 1)[0].strip()
        if not line:
            continue
        if not re.fullmatch(r"[1-9][0-9]{0,19}", line):
            raise Refused(f"{OWNERS} line {n} is not one numeric id")
        ids.add(int(line))
    return ids


def transferred(text):
    """The mod ids in .github/owner-transfers.txt: the first word of each line that isn't a comment."""
    return {line.split()[0] for line in text.decode("utf-8", "replace").splitlines()
            if line.strip() and not line.lstrip().startswith("#")}


def newest(records):
    """The record the index lists first: the latest `published` day, the first in the file on a tie."""
    return max(enumerate(records), key=lambda p: (p[1].get("published"), -p[0]))[1]


def eligible(changes, base_text, head_text, main_text, revoked_text, author_id, owners_text=b"", transfers_text=b"",
             native="off"):
    """`changes`: (status, path) of each file the pull request changes from where it leaves main. The texts are
    bytes: the entry where it leaves main, at its head and on main now, revoked.toml on main, and for a native mod
    .github/auto-merge-owners.txt and .github/owner-transfers.txt on main. `native`: NATIVE_AUTO_MERGE. What it
    adds: (id, kind, [versions])."""
    if len(changes) != 1 or changes[0][0] != "M" or not ENTRY.fullmatch(changes[0][1]):
        listed = ", ".join(f"{s} {p}" for s, p in changes[:5])
        raise Refused(f"it changes more than one modified mods/<id>.toml: {listed}")
    path = changes[0][1]
    id_ = ENTRY.fullmatch(path)[1]
    if main_text != base_text:
        raise Refused(f"{path} changed on main since the pull request left it")
    base, head = parse(base_text, f"{path} on main"), parse(head_text, f"{path} at its head")
    if base.get("id") != id_:
        raise Refused(f"{path} on main has id {base.get('id')!r}")
    kind = base.get("kind")
    if kind not in KINDS:
        raise Refused(f"its kind is {kind!r}: only {', '.join(KINDS)} updates merge without a reviewer")
    if kind == NATIVE and native not in ("shadow", "on"):
        raise Refused(f"its kind is {kind!r} and NATIVE_AUTO_MERGE is off: native updates wait for a reviewer")
    rest = lambda e: {k: v for k, v in e.items() if k != "versions"}  # noqa: E731
    if not same(rest(head), rest(base)):
        changed = sorted(k for k in {*rest(head), *rest(base)} if not same(head.get(k), base.get(k)))
        raise Refused(f"it changes more than its versions: {', '.join(changed)}")
    old, new = base.get("versions"), head.get("versions")
    if not isinstance(old, list) or not isinstance(new, list):
        raise Refused("versions is not a list of records")
    added = [v for v in new if not any(same(v, o) for o in old)]
    kept = [v for v in new if any(same(v, o) for o in old)]
    if not added or not same(kept, old):
        raise Refused("it doesn't only add versions: every earlier record stays as it was, in its order")
    if any(not isinstance(v, dict) for v in added):
        raise Refused("a new version is not a record")
    # The index lists versions by `published` day, newest first, keeping a same-day tie in this order, and the
    # launcher takes the first as the newest: a new record below one of the same day would list that one as newest.
    days = []
    for v in new:
        day = v.get("published") if isinstance(v, dict) else None
        if isinstance(day, str) and day in days and any(v is a for a in added):
            raise Refused(f"version {v.get('version')!r} is below a version of the same day {day}: put it above that"
                          " one (two new versions of one day always wait for a reviewer)")
        days.append(day)
    for v in added:
        if not (isinstance(v.get("file"), str) and v["file"].endswith(EXTENSIONS[kind])):
            raise Refused(f"version {v.get('version')!r}'s file is not a {EXTENSIONS[kind]}")
    if kind == NATIVE:
        # One package to check against the one before it, and it must list first.
        if len(added) != 1:
            raise Refused("a native mod's update adds exactly one version")
        if not old or any(not isinstance(o, dict) for o in old):
            raise Refused("a native mod's update needs an earlier version to compare with")
        day = added[0].get("published")
        days = [o.get("published") for o in old]
        if not (isinstance(day, str) and DAY.fullmatch(day)) or any(not isinstance(d, str) for d in days):
            raise Refused("every version of a native mod needs a `published` day (YYYY-MM-DD)")
        if any(d > day for d in days):
            raise Refused(f"version {added[0].get('version')!r} is not the newest: a later day is listed")
    ids = base.get("owner_ids")
    if not isinstance(ids, list) or not ids:
        raise Refused(f"{path} has no owner_ids")
    if not (type(author_id) is int and any(type(i) is int and i == author_id for i in ids)):
        raise Refused(f"the account that opened it (id {author_id}) is not in {path}'s owner_ids")
    if kind == NATIVE:
        if author_id not in vouched(owners_text):
            raise Refused(f"the account that opened it (id {author_id}) is not in {OWNERS}")
        if id_ in transferred(transfers_text):
            raise Refused(f"{id_} is in {TRANSFERS}")
    revoked = parse(revoked_text, "revoked.toml").get("revoked", [])
    if any(isinstance(r, dict) and r.get("id") == id_ for r in revoked):
        raise Refused(f"{id_} is in revoked.toml")
    if base.get("key") and any(not isinstance(v.get("signature"), str) for v in added):
        raise Refused("the entry has a key and a new version has no signature")
    return id_, kind, [str(v.get("version")) for v in added]


def native_pair(repo, id_, base_text, head_text, staged=True):
    """The packages tools/native-subset compares: the newest earlier version, from its release `<id>-<version>`, and
    the new one, from `staging` (`staged`) or, once published, its own release. Every part of a URL is checked
    against the shape fetch.sh accepts."""
    old = parse(base_text, "the entry").get("versions") or []
    new = parse(head_text, "the entry").get("versions") or []
    added = [v for v in new if isinstance(v, dict) and not any(same(v, o) for o in old)]
    records = [o for o in old if isinstance(o, dict)]
    if len(added) != 1 or not records or not all(isinstance(o.get("published"), str) for o in records):
        raise Refused("not one new version above an earlier one")
    previous, current = newest(records), added[0]
    for record in (previous, current):
        version, file, sha = (record.get(k) for k in ("version", "file", "sha256"))
        if not all(isinstance(v, str) for v in (version, file, sha)) or not (
                VERSION.fullmatch(version) and FILE.fullmatch(file) and SHA256.fullmatch(sha)):
            raise Refused(f"version {version!r} has a version, file or sha256 no release URL can hold")
    release = f"https://github.com/{repo}/releases/download"
    new_url = (f"{release}/staging/{current['sha256']}.hmod" if staged
               else f"{release}/{id_}-{current['version']}/{current['file']}")
    return {
        "version": current["version"],
        "old_url": f"{release}/{id_}-{previous['version']}/{previous['file']}",
        "old_sha256": previous["sha256"],
        "new_url": new_url,
        "new_sha256": current["sha256"],
    }


def pick(pulls, sha, repo, branch):
    """The one open pull request whose head is `sha` on `repo`'s `branch`. A fork's workflow run names no pull
    request, so it is found among the open ones."""
    found = [p for p in pulls if (p["sha"], p["repo"], p["ref"]) == (sha, repo, branch)]
    if len(found) != 1:
        raise Refused(f"{len(found)} open pull requests into main have head {sha} on {repo} {branch}")
    return found[0]["number"]


def check_passed(runs):
    """Whether the newest `check` check run GitHub Actions made on the head succeeded."""
    ours = [r for r in runs if r.get("name") == "check" and (r.get("app") or {}).get("slug") == "github-actions"]
    if not ours:
        return False
    newest_run = max(ours, key=lambda r: r["id"])
    return newest_run.get("status") == "completed" and newest_run.get("conclusion") == "success"


def gh(*args):
    out = subprocess.run(["gh", *args], capture_output=True, text=True)
    if out.returncode:
        raise Refused(f"gh {' '.join(args[:2])}: {out.stderr.strip()}")
    return out.stdout


def git(*args):
    return subprocess.run(["git", *args], capture_output=True, check=True).stdout


def blob(commit, path):
    """`path` at `commit`, bytes; refused unless it is a regular file."""
    tree = git("ls-tree", "-z", commit, "--", path)
    if not tree:
        raise Refused(f"{path} is not at {commit[:12]}")
    mode_, kind, _ = tree.split(b" ", 2)
    if kind != b"blob" or mode_ not in (b"100644", b"100755"):
        raise Refused(f"{path} at {commit[:12]} is not a regular file")
    return git("show", f"{commit}:{path}")


def listed(commit, path):
    """`path` at `commit` like `blob`, or nothing when it isn't there: a missing list vouches for no one."""
    return blob(commit, path) if git("ls-tree", commit, "--", path) else b""


def sdk_pins(tags, tag_commit, mixins_source):
    """Each released SDK's engine commit and the horizon-mixins revision it builds (None when it names none).
    `tags`: release tags, newest first; `tag_commit(tag)`: the commit the tag names; `mixins_source(commit)`:
    MIXINS_TOOL at that commit (None when absent). A tag whose commit isn't the one its name says counts for
    nothing."""
    pins = []
    for tag in [t for t in tags if SDK_TAG.fullmatch(t)][:MAX_SDK_RELEASES]:
        commit = SDK_TAG.fullmatch(tag)[1]
        if tag_commit(tag) != commit:
            continue
        found = MIXINS_REV.search(mixins_source(commit) or "")
        pins.append((commit, found[1] if found else None))
    return pins


def released_pins():
    """sdk_pins from horizon-rust/horizon through the API: published releases only, never a draft."""
    tags = gh("api", "--paginate", f"repos/{ENGINE}/releases?per_page=100", "--jq",
              ".[] | select(.draft | not) | .tag_name").split()

    # Every sdk- tag in one call; an annotated one costs one more.
    refs = {r["ref"].removeprefix("refs/tags/"): r["object"]
            for r in json.loads(gh("api", f"repos/{ENGINE}/git/matching-refs/tags/sdk-"))}

    def tag_commit(tag):
        ref = refs.get(tag)
        if ref and ref["type"] == "tag":
            ref = json.loads(gh("api", f"repos/{ENGINE}/git/tags/{ref['sha']}"))["object"]
        return ref["sha"] if ref and ref["type"] == "commit" else None

    def mixins_source(commit):
        try:
            content = gh("api", f"repos/{ENGINE}/contents/{MIXINS_TOOL}?ref={commit}", "--jq", ".content")
        except Refused:
            return None
        return base64.b64decode(content).decode("utf-8", "replace")

    return sdk_pins(tags, tag_commit, mixins_source)


def pins_line(pins):
    return " ".join(f"{h}={m or '-'}" for h, m in pins)


def entry_texts(base, head, main):
    """The changes from `base` to `head`, and the entry's text at base, head and main (empty unless the changes are
    one entry)."""
    diff = git("diff", "--name-status", "--no-renames", "-z", base, head).decode("utf-8").split("\0")
    changes = list(zip(diff[0::2], diff[1::2]))
    path = changes[0][1] if changes else ""
    if len(changes) == 1 and ENTRY.fullmatch(path):
        return changes, path, [blob(c, path) for c in (base, head, main)]
    return changes, path, [b""] * 3


def decide(env):
    if env["RUN_EVENT"] != "pull_request" or env["RUN_PATH"] != ".github/workflows/check.yml":
        raise Refused(f"not a pull request's check ({env['RUN_EVENT']}, {env['RUN_PATH']})")
    repo, sha = env["GH_REPO"], env["HEAD_SHA"]
    if not SHA.fullmatch(sha):
        raise Refused("no head commit")
    lines = gh("api", "--paginate", f"repos/{repo}/pulls?state=open&base=main&per_page=100", "--jq",
               ".[] | {number, sha: .head.sha, repo: .head.repo.full_name, ref: .head.ref}")
    n = pick([json.loads(line) for line in lines.splitlines() if line], sha, env["HEAD_REPO"], env["HEAD_BRANCH"])
    pr = json.loads(gh("api", f"repos/{repo}/pulls/{n}"))
    if (pr["state"], pr["base"]["ref"], pr["head"]["sha"]) != ("open", "main", sha):
        raise Refused(f"#{n} is not open into main at {sha}")
    if pr.get("draft"):
        raise Refused(f"#{n} is a draft")
    runs = json.loads(gh("api", f"repos/{repo}/commits/{sha}/check-runs?check_name=check&per_page=100"))
    if not check_passed(runs["check_runs"]):
        raise Refused(f"the required check `check` is not a success on {sha}")
    base = gh("api", f"repos/{repo}/compare/main...{sha}", "--jq", ".merge_base_commit.sha").strip()
    if not SHA.fullmatch(base):
        raise Refused("no merge base")
    git("fetch", "-q", "--no-tags", "--depth=1", "origin", base, f"+refs/pull/{n}/head:refs/owner/pr",
        "+refs/heads/main:refs/owner/main")
    if git("rev-parse", "refs/owner/pr").decode().strip() != sha:
        raise Refused(f"#{n}'s head moved on from {sha}")
    main = git("rev-parse", "refs/owner/main").decode().strip()
    changes, path, texts = entry_texts(base, sha, main)
    lists = [listed(main, OWNERS), listed(main, TRANSFERS)]
    native = mode(env.get("NATIVE_AUTO_MERGE", ""))
    id_, kind, versions = eligible(changes, *texts, blob(main, "revoked.toml"), pr["user"]["id"], *lists, native)
    out = {"pr": n, "kind": KINDS[kind], "id": id_}
    out["entry"], out["revoked"] = (git("rev-parse", f"{main}:{p}").decode().strip() for p in (path, "revoked.toml"))
    if kind == NATIVE:
        pins = released_pins()
        if not pins:
            raise Refused(f"no SDK release of {ENGINE} to check the package's pin against")
        out.update(native_pair(repo, id_, texts[0], texts[1]), native="true", pins=pins_line(pins))
        out["owners"], out["transfers"] = (git("rev-parse", f"{main}:{p}").decode().strip()
                                           for p in (OWNERS, TRANSFERS))
        print(f"#{n}: {id_} {', '.join(versions)}, an owner's update of a native mod (opened by id "
              f"{pr['user']['id']}): the entry's rules hold; the package check decides ({native})")
    else:
        print(f"#{n}: {id_} {', '.join(versions)}, an owner's update of {KINDS[kind]} (opened by id "
              f"{pr['user']['id']})")
    return out


def replay(env):
    """Every pull request of REPLAY_PRS (else every open one into main) and merge commit of REPLAY_COMMITS, read
    as `decide` reads one, as if NATIVE_AUTO_MERGE were `shadow`: (rows, pairs), each row (label, verdict) and
    each pair a native update's packages for the replay's check."""
    repo = env["GH_REPO"]
    numbers = re.split(r"[\s,]+", env.get("REPLAY_PRS", "").strip())
    commits = re.split(r"[\s,]+", env.get("REPLAY_COMMITS", "").strip())
    numbers, commits = [n for n in numbers if n], [c for c in commits if c]
    if any(not re.fullmatch(r"[1-9][0-9]{0,6}", n) for n in numbers) or any(not SHA.fullmatch(c) for c in commits):
        raise Refused("REPLAY_PRS takes pull request numbers and REPLAY_COMMITS 40-digit commits")
    if not numbers and not commits:
        numbers = gh("api", "--paginate", f"repos/{repo}/pulls?state=open&base=main&per_page=100", "--jq",
                     ".[].number").split()
    git("fetch", "-q", "--no-tags", "--depth=1", "origin", "+refs/heads/main:refs/owner/main")
    main = git("rev-parse", "refs/owner/main").decode().strip()
    lists = [listed(main, OWNERS), listed(main, TRANSFERS)]
    revoked = blob(main, "revoked.toml")
    rows, pairs = [], []

    def one(label, base, head, main_commit, author, staged):
        changes, path, texts = entry_texts(base, head, main_commit)
        try:
            verdict = "eligible: " + " ".join(eligible(changes, *texts, revoked, author, *lists, "shadow")[2])
        except Refused as e:
            verdict = f"refused: {e}"
        rows.append((label, verdict))
        if len(changes) == 1 and ENTRY.fullmatch(path) and parse(texts[0], path).get("kind") == NATIVE:
            id_ = ENTRY.fullmatch(path)[1]
            try:
                pair = native_pair(repo, id_, texts[0], texts[1], staged)
            except Refused:
                return
            pairs.append({"label": label, "id": id_, "entry": verdict.split(":")[0], **pair})

    for n in numbers:
        try:
            pr = json.loads(gh("api", f"repos/{repo}/pulls/{n}"))
            head = pr["head"]["sha"]
            base = gh("api", f"repos/{repo}/compare/main...{head}", "--jq", ".merge_base_commit.sha").strip()
            if not (SHA.fullmatch(base) and SHA.fullmatch(head)):
                raise Refused("no merge base")
            git("fetch", "-q", "--no-tags", "--depth=1", "origin", base, f"+refs/pull/{n}/head:refs/owner/pr")
            one(f"#{n}", base, head, main, pr["user"]["id"], True)
        except (Refused, subprocess.CalledProcessError, KeyError, ValueError) as e:
            rows.append((f"#{n}", f"refused: {e}"))
    for c in commits:
        try:
            git("fetch", "-q", "--no-tags", "--depth=2", "origin", c)
            parent = git("rev-parse", f"{c}^1").decode().strip()
            pulls = json.loads(gh("api", f"repos/{repo}/commits/{c}/pulls"))
            author = pulls[0]["user"]["id"] if pulls else 0
            # Read as it was when it merged: main was its parent.
            one(c[:12], parent, c, parent, author, False)
        except (Refused, subprocess.CalledProcessError, KeyError, ValueError) as e:
            rows.append((c[:12], f"refused: {e}"))
    return rows, pairs


def shown(text):
    """Text from a pull request, safe in a Markdown table: no markup, links or control characters."""
    return re.sub(r"[^A-Za-z0-9 .,:;_()/#'=+-]", "?", str(text))[:300]


def main():
    # File names, TOML keys and versions are the pull request's: a line of them must not be a workflow command
    # (::set-output:: would set `pr`). The token is never printed, so commands stay off for the whole step.
    print(f"::stop-commands::{secrets.token_hex(16)}", flush=True)
    summary = os.environ.get("GITHUB_STEP_SUMMARY", os.devnull)
    output = os.environ.get("GITHUB_OUTPUT", os.devnull)
    if sys.argv[1:] == ["replay"]:
        try:
            rows, pairs = replay(os.environ)
            pins = released_pins()
        except Refused as e:
            print(f"replay: {e}")
            return 1
        with open(summary, "a") as f:
            f.write("## Entries\n\n| Pull request or commit | Entry rules |\n| --- | --- |\n")
            f.writelines(f"| {shown(label)} | {shown(verdict)} |\n" for label, verdict in rows)
        with open(output, "a") as f:
            f.write(f"pairs={json.dumps(pairs, separators=(',', ':'))}\npins={pins_line(pins)}\n")
        print(f"{len(rows)} read, {len(pairs)} native pairs to check")
        return 0
    try:
        out = decide(os.environ)
    except Refused as e:
        message = f"Not an owner update that merges by itself: {e}. It waits for a reviewer."
        print(message)
        with open(summary, "a") as f:
            f.write(message + "\n")
        return 0
    with open(output, "a") as f:
        f.write(f"sha={os.environ['HEAD_SHA']}\n")
        f.writelines(f"{k}={v}\n" for k, v in out.items())
    with open(summary, "a") as f:
        what = "the package check decides" if out.get("native") else "every rule holds"
        f.write(f"#{out['pr']}: an owner's update of {out['kind']}; {what}.\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
