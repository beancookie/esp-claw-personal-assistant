#!/usr/bin/env python3
"""Shared device-side Skill deployment helpers over the HTTP control plane.

Used by deploy/ithot_skill_deploy.py, deploy/assistant_skill_deploy.py and
other local Skill deployment scripts. Runs device Lua helpers through the same
temporary automation-rule runner protocol as the Rust admin API.

The device helper never reads or returns the contents of the configured device
configuration file.
"""
from __future__ import annotations

import json
import secrets
import time
import urllib.error
import urllib.parse
from pathlib import Path

from http_deploy import HttpDevice, RUNNER_LUA, device_storage_base

SKILL_HELPER_PATH = Path(__file__).resolve().parent / "skill_helper.lua"
SKIPPED_DOC_FILES = {"README.md", "README.zh-CN.md"}


def package_files(package: Path, skipped: set[str] | None = None):
    """Yield (relative_posix_path, bytes) for uploadable files in a Skill package."""
    skipped_files = SKIPPED_DOC_FILES if skipped is None else skipped
    for path in sorted(package.rglob("*")):
        if not path.is_file():
            continue
        relative = path.relative_to(package)
        if relative.as_posix() in skipped_files:
            continue
        if any(part.startswith(".") or part == "__pycache__" for part in relative.parts):
            continue
        yield relative.as_posix(), path.read_bytes()


def ensure_parent_directory(device: HttpDevice, path: str) -> None:
    parent = path.rsplit("/", 1)[0]
    if not parent or parent == "/":
        return
    device.request("POST", "/api/files/mkdir", data={"path": parent, "recursive": True})


def _retry_conflict(operation, attempts: int = 4):
    for attempt in range(attempts):
        try:
            return operation()
        except urllib.error.HTTPError as error:
            if error.code != 409 or attempt == attempts - 1:
                raise
            time.sleep(0.25 * (attempt + 1))


def _start_schedule(device: HttpDevice, key: str, rule: dict) -> None:
    _retry_conflict(lambda: device.add_rule(rule))
    schedules = device.get_json("/api/automation/schedules")
    now_ms = int(schedules.get("now_ms", 0))
    schedule = {
        "id": key,
        "enabled": True,
        "kind": "once",
        "start_at_ms": str(now_ms + 3600000),
        "end_at_ms": "0",
        "interval_ms": "0",
        "cron_expr": "",
        "event_type": "schedule",
        "event_key": key,
        "source_channel": "time",
        "chat_id": "",
        "content_type": "trigger",
        "session_policy": "trigger",
        "text": key,
        "payload_json": "{}",
        "max_runs": 0,
    }
    _retry_conflict(lambda: device.request("POST", "/api/automation/schedules", data=schedule))
    _retry_conflict(lambda: device.request(
        "POST",
        "/api/automation/schedules/" + urllib.parse.quote(key, safe="") + "/trigger",
    ))


def _wait_result(device: HttpDevice, http_result: str, timeout_s: float):
    deadline = time.monotonic() + timeout_s
    while time.monotonic() < deadline:
        try:
            status, text = device.request("GET", http_result, timeout=5)
            if status == 200 and text:
                return text
        except urllib.error.HTTPError as error:
            if error.code != 404:
                raise
        time.sleep(0.25)
    raise TimeoutError(f"temporary device script timed out after {timeout_s:.0f}s")


def _cleanup_temporary(device: HttpDevice, key: str, paths) -> None:
    try:
        device.request(
            "DELETE",
            "/api/automation/schedules/" + urllib.parse.quote(key, safe=""),
        )
    except Exception:
        pass
    try:
        device.remove_rule(key)
    except Exception:
        pass
    for path in paths:
        try:
            device.delete_file(path)
        except Exception:
            pass


def run_device_lua(device: HttpDevice, script_path: str, script_args: dict,
                   timeout_s: float = 20.0, action_timeout_ms: int = 15000,
                   upload_helper: bytes | None = None):
    """Run one Lua file on the device through a temporary scheduler action.

    With upload_helper, the helper receives action args (action/status/publish).
    Without it, the target script receives script_args directly through the
    standard Lua `args` global.
    """
    key = "skilld_" + secrets.token_hex(4)
    runner_path = f"/scripts/{key}_runner.lua"
    result_name = f"{key}_result.txt"
    storage_base = device_storage_base(device)
    fs_runner = f"{storage_base}/scripts/{key}_runner.lua"
    fs_result = f"{storage_base}/scripts/{result_name}"
    http_result = f"/files/scripts/{result_name}"

    paths = [runner_path, f"/scripts/{result_name}"]
    try:
        target_fs = f"{storage_base}{script_path}"
        action_args = dict(script_args)
        if upload_helper is not None:
            helper_http_path = f"/scripts/{key}_helper.lua"
            fs_helper = f"{storage_base}/scripts/{key}_helper.lua"
            paths.append(helper_http_path)
            device.upload_file(helper_http_path, upload_helper)
            target_fs = fs_helper

        runner = RUNNER_LUA.replace("__HELPER__", target_fs).replace("__RESULT__", fs_result)
        device.upload_file(runner_path, runner.encode("utf-8"))
        device.delete_file(f"/scripts/{result_name}")

        rule = {
            "id": key,
            "description": "Temporary device Skill deployment helper",
            "enabled": True,
            "consume_on_match": True,
            "match": {"event_type": "schedule", "event_key": key},
            "actions": [
                {
                    "type": "run_script",
                    "fail_open": True,
                    "input": {
                        "path": fs_runner,
                        "args": action_args,
                        "timeout_ms": action_timeout_ms,
                    },
                }
            ],
        }
        _start_schedule(device, key, rule)
        raw = _wait_result(device, http_result, timeout_s)
        return json.loads(raw)
    finally:
        _cleanup_temporary(device, key, paths)


def run_helper(device: HttpDevice, action: str, arguments=None,
               timeout_s: float = 20.0, action_timeout_ms: int = 15000):
    payload = {"action": action}
    if arguments:
        payload.update(arguments)
    result = run_device_lua(
        device,
        "/scripts/unused.lua",
        payload,
        timeout_s=timeout_s,
        action_timeout_ms=action_timeout_ms,
        upload_helper=SKILL_HELPER_PATH.read_bytes(),
    )
    if not result.get("called"):
        raise RuntimeError(f"helper action {action} raised: {result.get('value')}")
    value = result.get("value")
    error = result.get("error")
    if value is None and error is not None:
        detail = error.get("message") if isinstance(error, dict) else error
        code = error.get("code") if isinstance(error, dict) else None
        prefix = f"{code}: " if code else ""
        raise RuntimeError(f"helper action {action} failed: {prefix}{detail}")
    return value
