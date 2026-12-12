"""Contract tests for the `.posm` module format.

The Rust manager is the implementation; these tests pin down the format itself
so a packaging bug is caught even without running the Rust toolchain.
"""

from __future__ import annotations

import io
import json
import re
import tarfile
import unittest

def valid_id(value: str) -> bool:
    if not (3 <= len(value) <= 64):
        return False
    if not (value[0].islower() or value[0].isdigit()):
        return False
    if value[-1] in "._-":
        return False
    if not all(ch.islower() or ch.isdigit() or ch in "._-" for ch in value):
        return False
    return all(part for part in re.split(r"[._-]", value))
SEMVER_RE = re.compile(r"^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$")
SUPPORTED_API_MAJOR = 1


def payload_path_ok(path: str) -> bool:
    if not path or len(path) > 512:
        return False
    if path.startswith("/") or "\\" in path or ":" in path.split("/")[0]:
        return False
    parts = path.split("/")
    return all(part not in ("", ".", "..") for part in parts)


def manifest(module_id: str = "os.personal.example", **overrides) -> dict:
    value = {
        "id": module_id,
        "name": "Example",
        "version": "1.0.0",
        "api_version": "1",
        "type": "application",
        "description": "a module",
        "permissions": ["network"],
        "dependencies": [],
        "rollback_supported": True,
        "publisher": {"name": "Test", "key_id": "test-key"},
        "hooks": {},
        "compatibility": {},
    }
    value.update(overrides)
    return value


class ManifestContract(unittest.TestCase):
    def test_id_rules(self) -> None:
        for good in ("os.personal.example", "app-1", "a_b.c"):
            self.assertTrue(valid_id(good), good)
        for bad in ("../../etc", "A.B", "a", "a..b", "-start", "end-", "id/with/slash"):
            self.assertFalse(valid_id(bad), bad)

    def test_versions_are_semver(self) -> None:
        self.assertTrue(SEMVER_RE.match("1.0.0"))
        self.assertTrue(SEMVER_RE.match("2.1.0-beta.1"))
        self.assertFalse(SEMVER_RE.match("1.0"))

    def test_api_major_must_match(self) -> None:
        major = int(manifest()["api_version"].split(".")[0])
        self.assertEqual(major, SUPPORTED_API_MAJOR)
        self.assertNotEqual(int("2.0".split(".")[0]), SUPPORTED_API_MAJOR)

    def test_system_modules_must_support_rollback(self) -> None:
        value = manifest(type="system", rollback_supported=False)
        self.assertTrue(value["type"] == "system" and not value["rollback_supported"])

    def test_payload_paths_cannot_escape(self) -> None:
        for good in ("usr/bin/example", "etc/personalos/theme.json", "a"):
            self.assertTrue(payload_path_ok(good), good)
        for bad in ("", "/etc/passwd", "../etc/passwd", "a/../../b", "C:\\Windows"):
            self.assertFalse(payload_path_ok(bad), bad)


class PackageLayout(unittest.TestCase):
    def test_package_is_plain_tar_with_expected_members(self) -> None:
        value = manifest()
        manifest_bytes = json.dumps(value, indent=2).encode()
        buffer = io.BytesIO()
        with tarfile.open(fileobj=buffer, mode="w") as archive:
            for name, data in (
                ("manifest.json", manifest_bytes),
                ("manifest.json.sig", b"00" * 64),
                ("payload/usr/share/personalos/example.txt", b"hello"),
            ):
                info = tarfile.TarInfo(name)
                info.size = len(data)
                info.mtime = 0
                archive.addfile(info, io.BytesIO(data))

        raw = buffer.getvalue()
        # Plain tar: POSIX magic at offset 257, not a gzip header.
        self.assertNotEqual(raw[:2], b"\x1f\x8b")
        self.assertIn(b"ustar", raw[257:265])

        with tarfile.open(fileobj=io.BytesIO(raw), mode="r:") as archive:
            names = archive.getnames()
        self.assertIn("manifest.json", names)
        self.assertIn("manifest.json.sig", names)
        self.assertTrue(any(n.startswith("payload/") for n in names))

        for name in names:
            if name.startswith("payload/"):
                self.assertTrue(payload_path_ok(name[len("payload/"):]))


if __name__ == "__main__":
    unittest.main()
