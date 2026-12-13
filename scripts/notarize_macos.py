#!/usr/bin/env python3
"""Submit only a signed release executable. Retain a receipt tied to its bytes."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import zipfile


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def verify_receipt(submission, log, zip_hash, cdhash):
    if submission.get("status") != "Accepted" or log.get("status") != "Accepted":
        raise ValueError("Apple 未通过公证")
    if not submission.get("id") or submission["id"] != log.get("jobId"):
        raise ValueError("公证任务编号不匹配")
    if log.get("sha256") != zip_hash:
        raise ValueError("公证压缩包摘要不匹配")
    if not any(item.get("cdhash") == cdhash for item in log.get("ticketContents", [])):
        raise ValueError("公证票据未包含该程序的签名哈希")


def credentials():
    profile = os.environ.get("MAKO_NOTARY_PROFILE")
    if profile:
        return ["--keychain-profile", profile]
    apple_id, password = (os.environ.get(name) for name in ("APPLE_ID", "APPLE_PASSWORD"))
    if not apple_id or not password:
        raise SystemExit("请配置 MAKO_NOTARY_PROFILE 或 Apple ID 和应用专用密码")
    return ["--apple-id", apple_id, "--password", password, "--team-id", "34FC22LBT5"]


def notary(*args):
    # Never include the command line (which can contain credentials) in errors.
    proc = subprocess.run(["/usr/bin/xcrun", "notarytool", *args, *credentials()],
                          capture_output=True, text=True)
    if proc.returncode:
        raise SystemExit(f"Apple {args[0]} 请求失败，请检查公证凭证、网络和任务状态")
    return json.loads(proc.stdout)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--binary", type=Path, required=True)
    p.add_argument("--receipt", type=Path, required=True)
    args = p.parse_args()
    binary = args.binary.resolve()
    subprocess.run([str(Path(__file__).with_name("macos_sign.sh")), "verify", str(binary)], check=True)
    details = subprocess.run(["/usr/bin/codesign", "-dv", "--verbose=4", str(binary)],
                             capture_output=True, text=True, check=True).stderr
    cdhash = re.search(r"^CDHash=([0-9a-f]+)$", details, re.M).group(1)
    original = digest(binary)
    with tempfile.TemporaryDirectory(prefix="mako-notary-") as tmp:
        archive = Path(tmp) / "mako.zip"
        with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as z:
            z.write(binary, "mako")
        zipped = digest(archive)
        result = notary("submit", str(archive), "--wait", "--timeout", "20m", "--output-format", "json")
        print("Apple 公证任务", result["id"], result["status"])
        log = notary("log", result["id"])
        verify_receipt(result, log, zipped, cdhash)
    if digest(binary) != original:
        raise SystemExit("公证期间程序发生变化，请重新检查构建")
    args.receipt.parent.mkdir(parents=True, exist_ok=True)
    args.receipt.write_text(json.dumps(dict(result, sha256=original, archive_sha256=zipped,
                                            cdhash=cdhash), indent=2) + "\n")
    print("Apple 已通过公证，程序签名及文件摘要一致。")


if __name__ == "__main__":
    main()
