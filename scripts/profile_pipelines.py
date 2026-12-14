"""Join LARP_PIPELINE_PROFILE reports. Times are summed worker times, not wall time."""

import argparse
from collections import Counter, defaultdict
import csv
from pathlib import Path
import re
import struct
import subprocess
import tempfile


def read_rows(path):
    with path.open(encoding="utf-8", newline="") as stream:
        # The running process may still be appending its last buffered block.
        yield from csv.DictReader(line for line in stream if line.endswith("\n"))


def summarize(shaders, pipelines):
    """Charge a PSO once to its first stage, keeping partner and variant counts."""
    metadata = {(s["source"], s["variant"]): s for s in shaders}
    families = defaultdict(dict)
    for p in pipelines:
        source, kind = p["first"], p["kind"]
        group = families[kind]
        if source not in group:
            group[source] = dict(source=source, requests=0, makes=0, loads=0,
                                 driver_us=0, max_us=0, pixels=set(), states=set(),
                                 variants=set(), actions=Counter())
        row = group[source]
        row["requests"] += 1
        row["actions"][p["action"]] += 1
        us = int(p["driver_us"])
        row["driver_us"] += us
        row["max_us"] = max(row["max_us"], us)
        row["pixels"].add(p["pixel"])
        row["states"].add((p["bias"], p["clamp_bits"], p["slope_bits"]))
        row["variants"].add(p["pso"])

    for kind, group in sorted(families.items()):
        total = sum(r["driver_us"] for r in group.values())
        cumulative = 0
        for row in sorted(group.values(), key=lambda r: (-r["driver_us"], r["source"])):
            actions = row.pop("actions")
            row["makes"], row["loads"] = actions["make"], actions["load"]
            row["reuses"] = actions["shared"] + actions["resident"]
            row["skipped"] = actions["skipped"]
            row["pixels"] = len(row["pixels"] - {""})
            row["states"] = len(row["states"])
            row["variants"] = len(row["variants"])
            cumulative += row["driver_us"]
            s = metadata.get((row["source"], "base"), {})
            yield dict(kind=kind, **row, share_pct=round(100 * row["driver_us"] / (total or 1), 5),
                       cumulative_pct=round(100 * cumulative / (total or 1), 5),
                       **{k: s.get(k, "") for k in ("translation_us", "dxbc", "bytes",
                          "native_bytes", "vgprs", "wave64", "resources", "replaced")})


def instruction_counts(disassembly):
    """Count textual DXIL instructions and branches to earlier labels, a loop proxy."""
    instructions = branches = backwards = 0
    inside = False
    for raw in disassembly.splitlines():
        line = raw.strip()
        if line.startswith("define "):
            inside, labels = True, {"0"}
        elif line == "}":
            inside = False
        elif inside:
            label = re.match(r"(?:;\s*<label>:)?([\w.]+):?(?:\s*;.*)?$", line)
            if label and (line.startswith(";") or ":" in line):
                labels.add(label[1])
            elif line and not line.startswith((";", "]", "i32 ")):
                instructions += 1
                if line.startswith(("br ", "switch ")):
                    branches += 1
                    backwards += sum(t in labels for t in re.findall(r"label %([\w.]+)", line))
    return instructions, branches, backwards


def annotate(rows, cache, dxc, replacements=None):
    """Only disassemble entries matching the requested DXBC digests."""
    wanted = {r["dxbc"] for r in rows if r["dxbc"]}
    found = {}
    with tempfile.TemporaryDirectory() as tmp:
        shader = Path(tmp) / "sample.dxil"

        def inspect(digest, data):
            shader.write_bytes(data)
            output = subprocess.check_output([dxc, "-dumpbin", shader], text=True)
            found[digest] = instruction_counts(output)
            wanted.remove(digest)

        # The disk translation retains the original DXIL. Only use a
        # replacement when its actual container checksum matches the trace.
        if replacements:
            for path in replacements.rglob("*.dxil"):
                with path.open("rb") as stream:
                    head = stream.read(20)
                    digest = head[4:20].hex()
                    if head[:4] == b"DXBC" and digest in wanted:
                        inspect(digest, head + stream.read())
        for path in (cache / "shaders").glob("??/*"):
            if not wanted:
                break
            if not re.fullmatch("[0-9a-f]{64}", path.parent.name + path.name):
                continue
            with path.open("rb") as stream:
                head = stream.read(32)
                digest = head[16:32].hex()
                if digest not in wanted or head[:4] != b"VSH5" or head[12:16] != b"DXBC":
                    continue
                size = struct.unpack_from("<I", head, 8)[0]
                if not 20 <= size <= path.stat().st_size - 44:
                    raise ValueError(f"Bad DXBC length in {path}")
                inspect(digest, head[12:] + stream.read(size - 20))
    for row in rows:
        values = found.get(row["dxbc"], ("", "", ""))
        row.update(zip(("instructions", "branches", "backward_edges"), values))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--top", type=int, default=10, help="rows per family to print and inspect")
    parser.add_argument("--csv", type=Path, help="full ranking, one row per first shader")
    parser.add_argument("--cache", type=Path, help="optional cache root for DXIL instruction counts")
    parser.add_argument("--replacements", type=Path, help="optional replacement folder alongside --cache")
    parser.add_argument("--dxc", default="dxc")
    args = parser.parse_args()
    pairs = list(args.directory.glob("*-pipelines.csv"))
    if len(pairs) != 1 or args.top < 1:
        parser.error("use one process per profile directory and a positive --top")
    shaders = list(read_rows(pairs[0].with_name(pairs[0].name.replace("-pipelines", "-shaders"))))
    rows = list(summarize(shaders, read_rows(pairs[0])))
    if not rows:
        parser.error("no complete pipeline rows")
    families = defaultdict(list)
    for row in rows:
        families[row["kind"]].append(row)
    if args.cache:
        annotate([r for group in families.values() for r in group[:args.top]],
                 args.cache, args.dxc, args.replacements)
    for kind, group in families.items():
        print(f"{kind}  {len(group)} first stages  {sum(r['requests'] for r in group)} jobs  "
              f"{sum(r['makes'] for r in group)} creations  "
              f"{sum(r['driver_us'] for r in group) / 1e6:.3f} driver worker seconds")
        if group[-1]["cumulative_pct"]:
            print("  ".join(f"{p}% in {next(i for i, r in enumerate(group, 1) if r['cumulative_pct'] >= p)}"
                            for p in (50, 75, 90)))
        for row in group[:args.top]:
            detail = f"  {row['instructions']} instructions" if row.get("instructions") else ""
            print(f"  {row['source']}  {row['driver_us'] / 1e6:.3f}s  {row['makes']} creations  "
                  f"{row['pixels']} pixel partners  {row['states']} bias settings{detail}")
    if args.csv:
        with args.csv.open("w", encoding="utf-8", newline="") as stream:
            writer = csv.DictWriter(stream, fieldnames=list(rows[0]))
            writer.writeheader()
            writer.writerows(rows)


if __name__ == "__main__":
    main()
