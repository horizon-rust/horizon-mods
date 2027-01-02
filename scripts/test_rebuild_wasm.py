import pathlib
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).parent))
import rebuild_wasm


class Sources(unittest.TestCase):
    def test_the_next_version_is_one_the_entry_does_not_list(self):
        self.assertEqual(rebuild_wasm.next_version("0.1.3", {"0.1.3"}), "0.1.4")
        self.assertEqual(rebuild_wasm.next_version("2.0.9", {"2.0.9", "2.0.10"}), "2.0.11")
        self.assertEqual(rebuild_wasm.next_version("0.8.6-preview.8", set()), "0.8.6-preview.9")

    def test_only_the_packages_own_version_moves(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = pathlib.Path(tmp, "Cargo.toml")
            path.write_text('[package]\nversion = "1.0.0"\n\n[dependencies.serde]\nversion = "1.0.0"\n')
            self.assertEqual(rebuild_wasm.set_version(path, "1.0.0", "1.0.1", "package"), 1)
            self.assertEqual(path.read_text(),
                             '[package]\nversion = "1.0.1"\n\n[dependencies.serde]\nversion = "1.0.0"\n')

    def test_the_source_is_the_published_version_not_newer_work(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = pathlib.Path(tmp)

            def git(*args):
                subprocess.run(["git", "-C", tmp, "-c", "user.name=t", "-c", "user.email=t@t", *args],
                               check=True, capture_output=True)

            def commit(version, extra):
                (repo / "hmod").mkdir(exist_ok=True)
                (repo / "hmod/horizon-mod.toml").write_text(f'id = "a"\nversion = "{version}"\n')
                (repo / "code").write_text(extra)
                git("add", "-A")
                git("commit", "-qm", extra)
                return subprocess.run(["git", "-C", tmp, "rev-parse", "HEAD"], check=True,
                                      capture_output=True, text=True).stdout.strip()

            git("init", "-q")
            released = commit("1.0.0", "released")
            git("tag", "v1.0.0")
            later = commit("1.0.0", "unreleased")
            commit("1.1.0", "next")
            self.assertEqual(rebuild_wasm.find_source(repo, "a", "1.0.0", None), (released, "hmod"))
            git("tag", "-d", "v1.0.0")
            self.assertEqual(rebuild_wasm.find_source(repo, "a", "1.0.0", None), (later, "hmod"))
            self.assertEqual(rebuild_wasm.find_source(repo, "a", "1.0.0", released), (released, "hmod"))
            with self.assertRaises(RuntimeError):
                rebuild_wasm.find_source(repo, "a", "2.0.0", None)


if __name__ == "__main__":
    unittest.main()
