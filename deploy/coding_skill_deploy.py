#!/usr/bin/env python3
"""Install the device-side Coding monitor Skill over the HTTP control plane (port 80).

The Skill package in mcp/coding_mcp/ is uploaded to /skills/coding_mcp and
published with skill.publish(). It only performs read-only status queries
against the Hub coding monitor snapshot derived from the device's configured
TTS route, so no credentials or configuration files are uploaded. Existing
personal_assistant data, router rules and unrelated device files are left
untouched.

Usage from the repository root:

    python deploy/coding_skill_deploy.py http://<device-ip>
    python deploy/coding_skill_deploy.py http://<device-ip> --status
    python deploy/coding_skill_deploy.py http://<device-ip> --verify
"""
from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

DEPLOY_DIR = Path(__file__).resolve().parent
REPO = DEPLOY_DIR.parent
sys.path.insert(0, str(DEPLOY_DIR))

from skill_deploy_common import (  # noqa: E402
    HttpDevice,
    ensure_parent_directory,
    package_files,
    run_device_lua,
    run_helper,
)

PACKAGE = REPO / "mcp" / "coding_mcp"
SKILL_ID = "coding_mcp"
DEVICE_SKILL_ROOT = f"/skills/{SKILL_ID}"
ENTRY_SCRIPT = "scripts/coding_call.lua"
DOC_PATH = "SKILL.md"
REQUIRED_MODULES = ["http", "json", "storage"]


def skill_options() -> dict:
    return {
        "skill_id": SKILL_ID,
        "entry_script": ENTRY_SCRIPT,
        "doc_path": DOC_PATH,
        "config_path": "",
        "required_modules": REQUIRED_MODULES,
    }


def run_verification(device: HttpDevice) -> None:
    target = f"{DEVICE_SKILL_ROOT}/{ENTRY_SCRIPT}"
    result = run_device_lua(
        device,
        target,
        {"action": "status"},
        timeout_s=20.0,
        action_timeout_ms=15000,
    )
    if not result.get("called"):
        raise RuntimeError(f"coding_mcp verification raised: {result.get('value')}")
    value = result.get("value")
    error = result.get("error")
    if value is None and error is not None:
        detail = error.get("message") if isinstance(error, dict) else error
        code = error.get("code") if isinstance(error, dict) else None
        prefix = f"{code}: " if code else ""
        raise RuntimeError(f"coding_mcp verification failed: {prefix}{detail}")
    if not isinstance(value, dict) or value.get("ok") is not True:
        raise RuntimeError("coding_mcp verification returned an unexpected result")
    print("coding_mcp: verification passed (read-only status call succeeded)")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("url", help="device base URL, for example http://<device-ip>")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--status", action="store_true", help="print Skill status, then exit")
    mode.add_argument(
        "--verify",
        action="store_true",
        help="run a read-only status verification call, then exit",
    )
    args = parser.parse_args()

    try:
        device = HttpDevice(args.url)
        options = skill_options()
        if args.status:
            value = run_helper(device, "status", options, timeout_s=15, action_timeout_ms=12000)
            print(json.dumps(value, ensure_ascii=False, indent=2))
            return 0
        if args.verify:
            run_verification(device)
            return 0

        if not (PACKAGE / DOC_PATH).is_file():
            raise RuntimeError("missing mcp/coding_mcp/SKILL.md")

        files = list(package_files(PACKAGE))
        files.sort(key=lambda item: item[0] == DOC_PATH)
        for relative, data in files:
            target = DEVICE_SKILL_ROOT + "/" + relative
            ensure_parent_directory(device, target)
            device.upload_file(target, data)
            print(f"uploaded {relative} ({len(data)} bytes)")

        value = run_helper(device, "publish", options, timeout_s=20, action_timeout_ms=15000)
        print(json.dumps(value, ensure_ascii=False, indent=2))
        return 0
    except Exception as error:
        print(f"deploy failed: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
