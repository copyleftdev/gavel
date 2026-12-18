#!/usr/bin/env python3
"""Rebuilds the inputs of the sealed HDFS demo from LogHub's own HDFS_v1 download, so this
repository ships no LogHub data. Then `sh SEAL_DIR/rerun.sh` checks them byte for byte
(MANIFEST.in) and replays the pipeline offline.

usage: fetch-hdfs-demo.py SEAL_DIR [--zip HDFS_v1.zip]

Without --zip it downloads HDFS_v1.zip (187 MB) from Zenodo into SEAL_DIR/.download.
Data: LogHub (https://github.com/logpai/loghub), see SEAL_DIR/NOTICE.md.
"""
import hashlib, os, re, sys, urllib.request, zipfile

URL = "https://zenodo.org/records/8196385/files/HDFS_v1.zip?download=1"
ZIP_SHA256 = "04f919f2185821f23f045dca611a7586429bdabc601bd7b43f30005f8e289b01"
BLK = re.compile(r"blk_-?\d+")


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def fetch(seal):
    path = os.path.join(seal, ".download", "HDFS_v1.zip")
    if not os.path.exists(path):
        os.makedirs(os.path.dirname(path), exist_ok=True)
        print(f"downloading {URL}", file=sys.stderr)
        urllib.request.urlretrieve(URL, path + ".part")
        os.replace(path + ".part", path)
    return path


def main(argv):
    if not argv or argv[0].startswith("-"):
        sys.exit(__doc__)
    seal = argv[0]
    zpath = argv[2] if argv[1:2] == ["--zip"] and len(argv) > 2 else fetch(seal)
    if sha256(zpath) != ZIP_SHA256:
        sys.exit(f"{zpath}: sha256 is not LogHub's HDFS_v1.zip ({ZIP_SHA256})")
    ids = open(os.path.join(seal, "ids.txt")).read().split()
    lines = {b: [] for b in ids}
    with zipfile.ZipFile(zpath) as z:
        # Byte for byte as the sealed records were built.
        with z.open("HDFS.log") as f:
            for line in f:
                text = line.decode("ascii", "replace").rstrip("\n")
                for b in set(BLK.findall(text)):
                    if b in lines:
                        lines[b].append(text)
        anomalous = set()
        with z.open("preprocessed/anomaly_label.csv") as f:
            next(f)
            for row in f:
                b, label = row.decode().strip().split(",")
                if b in lines and label == "Anomaly":
                    anomalous.add(b)
    blocks = os.path.join(seal, "blocks")
    os.makedirs(blocks, exist_ok=True)
    for b in ids:
        with open(os.path.join(blocks, b), "wb") as out:
            out.write("\n".join(lines[b]).encode())
    with open(os.path.join(seal, "truth.ids"), "w") as out:
        out.write("".join(b + "\n" for b in sorted(anomalous, key=str.encode)))
    print(f"built {len(ids)} blocks ({len(anomalous)} anomalous); now: sh {seal}/rerun.sh",
          file=sys.stderr)


if __name__ == "__main__":
    main(sys.argv[1:])
