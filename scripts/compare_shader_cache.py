"""Compare complete VSH5 output multisets from two isolated preparation runs."""

import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from hashlib import sha256
from pathlib import Path
import re
from struct import unpack_from


def fingerprint(path: Path) -> tuple[int, int, bytes, bytes]:
    data = path.read_bytes()
    if len(data) < 44 or not data.startswith(b"VSH5"):
        raise ValueError(f"Expected a VSH5 entry in {path}")
    stage, size = unpack_from("<II", data, 4)
    if stage >= 8 or 12 + size > len(data) - 32 or data[12:16] != b"DXBC":
        raise ValueError(f"Invalid VSH5 stage or DXIL length in {path}")
    # The last 32 bytes authenticate both the body and a build-dependent key.
    # Compare everything before them, including stage, DXIL and binding metadata.
    return stage, size, sha256(data[:-32]).digest(), sha256(data[12 + size:-32]).digest()


def inventory(root: Path) -> Counter:
    paths = (p for p in (root / "shaders").glob("??/*")
             if re.fullmatch("[0-9a-f]{64}", p.parent.name + p.name))
    with ThreadPoolExecutor(max_workers=8) as pool:
        counts = Counter(pool.map(fingerprint, paths))
    if not counts:
        raise ValueError(f"No shader entries under {root / 'shaders'}")
    return counts


def compute_diff(before: Counter, after: Counter) -> int:
    """Allow compute DXIL changes only. Binding comparison is a multiset, not per source."""
    def partitions(entries: Counter):
        graphics, bindings, programs = Counter(), Counter(), Counter()
        total = 0
        for (stage, size, body, metadata), count in entries.items():
            if stage == 7:  # HwStage::Cs in the VSH5 stage table
                bindings[metadata] += count
                programs[body] += count
                total += count * size
            else:
                graphics[body] += count
        return graphics, bindings, programs, total

    ga, ba, ca, size_a = partitions(before)
    gb, bb, cb, size_b = partitions(after)
    print(f"compute_before={ca.total()} compute_after={cb.total()} "
          f"removed={(ca - cb).total()} added={(cb - ca).total()} "
          f"bytes_before={size_a} bytes_after={size_b} "
          f"same_binding_multiset={ba == bb} same_noncompute={ga == gb}")
    return int(not ca or ba != bb or ga != gb)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path, help="reference LARP_CACHE_DIR")
    parser.add_argument("after", type=Path, help="candidate LARP_CACHE_DIR")
    parser.add_argument("--compute-diff", action="store_true",
                        help="Report compute changes, require identical binding and noncompute inventories")
    args = parser.parse_args()
    before, after = inventory(args.before), inventory(args.after)
    if args.compute_diff:
        return compute_diff(before, after)
    print(f"before={before.total()} after={after.total()} "
          f"missing={(before - after).total()} added={(after - before).total()}")
    return int(before != after)


if __name__ == "__main__":
    raise SystemExit(main())
