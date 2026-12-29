"""Verify an official Manager download offline. Requires the Python cryptography package."""
import argparse
import base64
import hashlib
import json
from pathlib import Path
import re

# Published independently at the versioned SDK trust policy linked in the README.
TRUSTED_KEY = "fa839a37a41239d32991d0aa86bd4e85d2f9f4004eb7f41dcf47c5615d3b52a0"


def verify_archive(path: Path, release_file: Path, signature_file: Path):
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey
    if release_file.stat().st_size > 32768 or signature_file.stat().st_size > 256:
        raise ValueError("invalid_metadata")
    raw = release_file.read_bytes()
    signature = base64.b64decode(signature_file.read_bytes().strip(), validate=True)
    Ed25519PublicKey.from_public_bytes(bytes.fromhex(TRUSTED_KEY)).verify(signature, raw)
    release = json.loads(raw)
    if release["format"] != "crimson-manager-release-v1" or not re.fullmatch("[a-f0-9]{40}", release["commit"]):
        raise ValueError("wrong_product")
    prefix = "crimson-manager-" + release["version"] + "-"
    entry = release["artifacts"][path.name]
    if not path.name.startswith(prefix) or path.stat().st_size != entry["size"]:
        raise ValueError("wrong_file")
    with path.open("rb") as stream:
        if hashlib.file_digest(stream, "sha256").hexdigest() != entry["sha256"]:
            raise ValueError("changed_download")
    return release["version"], release["commit"]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    args = parser.parse_args()
    try:
        version, commit = verify_archive(args.archive, args.archive.with_name("manager-release.json"),
                                         args.archive.with_name("manager-release.json.sig"))
    except ImportError:
        parser.exit(1, "Missing Python dependency: cryptography\n")
    except Exception:
        parser.exit(1, "The download or its signed release metadata could not be verified. Do not run it.\n")
    print(f"Verified Crimson Manager {version} at {commit}")
