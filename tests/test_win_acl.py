"""Windows trust check for a CLI Freefall runs (providers/_win_acl.py)."""

import os
import subprocess
import sys
from pathlib import Path

import pytest

from freefall.providers import _win_acl, chatgpt

ME = "S-1-5-21-1-2-3-1001"
FULL = 0x001F01FF
READ = 0x001200A9


def test_broad_groups_are_recognised():
    assert _win_acl.is_broad("S-1-1-0") and _win_acl.is_broad("S-1-5-32-545") and _win_acl.is_broad("S-1-5-11")
    assert _win_acl.is_broad("S-1-5-21-9-9-9-513")  # Domain Users
    assert not _win_acl.is_broad(ME) and not _win_acl.is_broad("S-1-5-18")


def test_write_by_a_broad_group_is_refused():
    ok = [(0, 0, FULL, "S-1-5-18"), (0, 0, FULL, ME), (0, 0, READ, "S-1-5-32-545")]
    assert not _win_acl.writable_by_broad(ok, is_dir=False)
    assert _win_acl.writable_by_broad([*ok, (0, 0, 0x2, "S-1-1-0")], is_dir=False)
    assert _win_acl.writable_by_broad([*ok, (0, 0, 0x00040000, "S-1-5-11")], is_dir=True)  # may change permissions
    # Append on a folder only makes subfolders; on a file it changes the file.
    assert not _win_acl.writable_by_broad([(0, 0, 0x4, "S-1-5-11")], is_dir=True)
    assert _win_acl.writable_by_broad([(0, 0, 0x4, "S-1-5-11")], is_dir=False)
    # An entry that only applies to children says nothing about this object; a deny grants nothing.
    assert not _win_acl.writable_by_broad([(0, 0x08, FULL, "S-1-1-0"), (1, 0, FULL, "S-1-1-0")], is_dir=True)
    # An entry of an unknown kind is not trusted.
    assert _win_acl.writable_by_broad([(5, 0, READ, "")], is_dir=False)


win_only = pytest.mark.skipif(sys.platform != "win32", reason="Windows access lists")


@win_only
def test_real_files(tmp_path):
    exe = tmp_path / "bin" / "codex.exe"
    exe.parent.mkdir()
    exe.write_bytes(b"MZ")
    assert _win_acl.current_user_sid().startswith("S-1-5-")
    assert _win_acl.safe_owner(exe) and _win_acl.safe_owner(exe.parent)
    assert _win_acl.safe_owner(Path(os.environ["SystemRoot"]) / "System32")
    assert not _win_acl.safe_owner(tmp_path / "missing")
    assert chatgpt.trusted_executable(exe) == str(exe)
    assert chatgpt.find_codex(None, env={"PATH": str(exe.parent)}, home=tmp_path / "nobody") == str(exe)
    assert chatgpt.find_codex(None, env={"PATH": "bin"}, home=tmp_path / "nobody") is None  # relative: skipped
    # Everyone may write: no longer trusted, by path or by search.
    r = subprocess.run(["icacls", str(exe), "/grant", "*S-1-1-0:(M)"], capture_output=True)
    if r.returncode:
        pytest.skip("icacls could not change the test file")
    assert not _win_acl.safe_owner(exe)
    assert chatgpt.trusted_executable(exe) is None
    assert chatgpt.find_codex(None, env={"PATH": str(exe.parent)}, home=tmp_path / "nobody") is None


@win_only
def test_child_environment_keeps_no_keys(tmp_path):
    exe = tmp_path / "bin" / "codex.exe"
    exe.parent.mkdir()
    exe.write_bytes(b"MZ")
    env = {
        "OPENAI_API_KEY": "x",
        "GEMINI_API_KEY": "x",
        "UserProfile": str(tmp_path),
        "SystemRoot": os.environ["SystemRoot"],
        "Path": r"C:\somewhere",
    }
    out = chatgpt.child_env(str(exe), env, tmp_path)
    assert "OPENAI_API_KEY" not in out and "GEMINI_API_KEY" not in out
    assert out["UserProfile"] == str(tmp_path)
    folders = out["PATH"].split(os.pathsep)
    assert folders[0] == str(exe.parent) and r"C:\somewhere" not in folders
    assert os.path.join(os.environ["SystemRoot"], "System32") in folders
