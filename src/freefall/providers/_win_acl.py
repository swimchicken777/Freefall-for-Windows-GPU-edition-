"""Windows: may a file or folder be trusted not to have been replaced?

The Windows counterpart of the POSIX check in `chatgpt._safe_owner` (owned by
root or the user, not writable by others). Here:

- the owner must be this user, SYSTEM, Administrators or TrustedInstaller, and
- no broad group (Everyone, Users, Authenticated Users, Guests and the like)
  may write to it, delete it, or change its permissions or owner.

An entry for one named account or group is accepted: only the owner or an
administrator can add one, and the Codex installer adds its own sandbox
accounts to its folder. Anything that cannot be read is not trusted.
"""

from __future__ import annotations

import ctypes
import re
import sys
from ctypes import wintypes
from pathlib import Path

TRUSTED_OWNERS = {
    "S-1-5-18",  # SYSTEM
    "S-1-5-32-544",  # Administrators
    "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464",  # TrustedInstaller
}
BROAD = {
    "S-1-1-0",  # Everyone
    "S-1-2-0",  # LOCAL
    "S-1-2-1",  # CONSOLE LOGON
    "S-1-5-2",  # NETWORK
    "S-1-5-3",  # BATCH
    "S-1-5-4",  # INTERACTIVE
    "S-1-5-7",  # ANONYMOUS LOGON
    "S-1-5-11",  # Authenticated Users
    "S-1-5-13",  # TERMINAL SERVER USER
    "S-1-5-14",  # REMOTE INTERACTIVE LOGON
    "S-1-5-15",  # This Organization
    "S-1-5-32-545",  # Users
    "S-1-5-32-546",  # Guests
    "S-1-5-32-547",  # Power Users
    "S-1-5-32-555",  # Remote Desktop Users
    "S-1-15-2-1",  # ALL APPLICATION PACKAGES
    "S-1-15-2-2",  # ALL RESTRICTED APPLICATION PACKAGES
}
# Domain or machine accounts everyone has: Guest, Domain Users, Domain Guests.
_BROAD_RID = re.compile(r"^S-1-5-21-\d+-\d+-\d+-(501|513|514)$")

_DELETE, _WRITE_DAC, _WRITE_OWNER = 0x00010000, 0x00040000, 0x00080000
_GENERIC_WRITE, _GENERIC_ALL = 0x40000000, 0x10000000
_COMMON = _DELETE | _WRITE_DAC | _WRITE_OWNER | _GENERIC_WRITE | _GENERIC_ALL
FILE_WRITE = _COMMON | 0x2 | 0x4  # write data, append data
DIR_WRITE = _COMMON | 0x2 | 0x40  # add file, delete child

_ALLOW = {0, 9}  # ACCESS_ALLOWED_ACE_TYPE, ACCESS_ALLOWED_CALLBACK_ACE_TYPE
_IGNORE = {1, 2, 10, 17}  # deny, audit, deny callback, mandatory label
_INHERIT_ONLY = 0x08


def is_broad(sid: str) -> bool:
    return sid in BROAD or bool(_BROAD_RID.match(sid))


def writable_by_broad(aces: list[tuple[int, int, int, str]], is_dir: bool) -> bool:
    """`aces` are (type, flags, access mask, SID). True when a broad group may
    change the object, or an entry is of a kind this check does not know."""
    mask = DIR_WRITE if is_dir else FILE_WRITE
    for kind, flags, access, sid in aces:
        if kind in _IGNORE or flags & _INHERIT_ONLY:
            continue
        if kind not in _ALLOW:
            return True
        if access & mask and is_broad(sid):
            return True
    return False


if sys.platform == "win32":
    _adv = ctypes.WinDLL("advapi32", use_last_error=True)
    _k32 = ctypes.WinDLL("kernel32", use_last_error=True)
    _adv.GetNamedSecurityInfoW.argtypes = [
        wintypes.LPCWSTR,
        ctypes.c_int,
        wintypes.DWORD,
        ctypes.POINTER(ctypes.c_void_p),
        ctypes.POINTER(ctypes.c_void_p),
        ctypes.POINTER(ctypes.c_void_p),
        ctypes.POINTER(ctypes.c_void_p),
        ctypes.POINTER(ctypes.c_void_p),
    ]
    _adv.GetNamedSecurityInfoW.restype = wintypes.DWORD
    _adv.ConvertSidToStringSidW.argtypes = [ctypes.c_void_p, ctypes.POINTER(wintypes.LPWSTR)]
    _adv.ConvertSidToStringSidW.restype = wintypes.BOOL
    _adv.GetAce.argtypes = [ctypes.c_void_p, wintypes.DWORD, ctypes.POINTER(ctypes.c_void_p)]
    _adv.GetAce.restype = wintypes.BOOL
    _adv.OpenProcessToken.argtypes = [wintypes.HANDLE, wintypes.DWORD, ctypes.POINTER(wintypes.HANDLE)]
    _adv.OpenProcessToken.restype = wintypes.BOOL
    _adv.GetTokenInformation.argtypes = [
        wintypes.HANDLE,
        ctypes.c_int,
        ctypes.c_void_p,
        wintypes.DWORD,
        ctypes.POINTER(wintypes.DWORD),
    ]
    _adv.GetTokenInformation.restype = wintypes.BOOL
    _k32.LocalFree.argtypes = [ctypes.c_void_p]
    _k32.LocalFree.restype = ctypes.c_void_p
    _k32.GetCurrentProcess.restype = wintypes.HANDLE
    _k32.CloseHandle.argtypes = [wintypes.HANDLE]

    def _sid_text(sid: int | None) -> str | None:
        if not sid:
            return None
        out = wintypes.LPWSTR()
        if not _adv.ConvertSidToStringSidW(sid, ctypes.byref(out)):
            return None
        try:
            return out.value
        finally:
            _k32.LocalFree(ctypes.cast(out, ctypes.c_void_p))

    _me: str | None = None

    def current_user_sid() -> str | None:
        global _me
        if _me:
            return _me
        token = wintypes.HANDLE()
        if not _adv.OpenProcessToken(_k32.GetCurrentProcess(), 0x0008, ctypes.byref(token)):  # TOKEN_QUERY
            return None
        try:
            need = wintypes.DWORD()
            _adv.GetTokenInformation(token, 1, None, 0, ctypes.byref(need))  # TokenUser
            buf = ctypes.create_string_buffer(need.value)
            if not _adv.GetTokenInformation(token, 1, buf, need.value, ctypes.byref(need)):
                return None
            _me = _sid_text(ctypes.cast(buf, ctypes.POINTER(ctypes.c_void_p))[0])
            return _me
        finally:
            _k32.CloseHandle(token)

    def read_security(path: str) -> tuple[str, list[tuple[int, int, int, str]]] | None:
        """(owner SID, entries of the access list) or None when it cannot be
        read or the object has no access list (which lets everyone in)."""
        owner, dacl, sd = ctypes.c_void_p(), ctypes.c_void_p(), ctypes.c_void_p()
        # SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION
        if _adv.GetNamedSecurityInfoW(path, 1, 0x1 | 0x4, ctypes.byref(owner), None, ctypes.byref(dacl), None, ctypes.byref(sd)):
            return None
        try:
            owner_sid = _sid_text(owner.value)
            if not owner_sid or not dacl.value:
                return None
            # ACL header: revision, pad, size (2), entry count (2), pad (2).
            count = ctypes.cast(dacl.value + 4, ctypes.POINTER(ctypes.c_ushort))[0]
            aces = []
            for i in range(count):
                ace = ctypes.c_void_p()
                if not _adv.GetAce(dacl, i, ctypes.byref(ace)) or not ace.value:
                    return None
                head = ctypes.cast(ace.value, ctypes.POINTER(ctypes.c_ubyte))
                kind, flags = head[0], head[1]
                access = ctypes.cast(ace.value + 4, ctypes.POINTER(wintypes.DWORD))[0]
                # The SID follows the mask in the entry kinds this check reads.
                sid = _sid_text(ace.value + 8) if kind in _ALLOW else ""
                if sid is None:
                    return None
                aces.append((kind, flags, access, sid))
            return owner_sid, aces
        finally:
            _k32.LocalFree(sd)

    def safe_owner(path: Path) -> bool:
        try:
            is_dir = path.is_dir()
            if not is_dir and not path.is_file():
                return False
        except OSError:
            return False
        info = read_security(str(path))
        if info is None:
            return False
        owner, aces = info
        me = current_user_sid()
        if owner not in TRUSTED_OWNERS and (not me or owner != me):
            return False
        return not writable_by_broad(aces, is_dir)

else:  # pragma: no cover - never reached: callers check the platform first

    def safe_owner(path: Path) -> bool:
        return False
