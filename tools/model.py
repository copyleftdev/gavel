#!/usr/bin/env python3
"""Independent model of jif's contract (README, Contract). Reads the simulation log and predicts
every run's stdout, --split output, rejects, exit code, call count and stop reason; any
difference fails. It also fails unless every question kind met every outcome.

usage: model.py SIM.jsonl   (crates/gavel-core/tests/sim.rs runs it after every simulation)
Written from the contract, not from the Rust code.
"""
import hashlib
import json
import sys

MODEL = "jev-1.14.0"
P = ["0", "0.3", "0.5", "0.51", "0.9", "1"]
SCORES = ["0", "0.25", "1", "1.5", "2", "2.75"]
LABELS = ["a", "b", "c"]
KINDS = ["noul", "choice", "score"]
OUTCOMES = ["answered", "not-utf8", "secret", "fault:Transport", "malformed", "wrong-model",
            "replay-miss"]


def outcome(salt, payload):
    h = hashlib.sha256(f"{salt}:{payload}".encode()).digest()
    model = "jev-1.16.0" if h[1] % 13 == 0 else MODEL
    k = h[0] % 8
    if k < 6:
        return ("answer", (k, LABELS[h[3] % 3]), model)
    return ("fault",) if k == 6 else ("malformed",)


def frame(data, sep, max_records, max_bytes):
    """Records as grep reads them, then the stop reason (or None)."""
    parts = data.split(bytes([sep]))
    if parts and parts[-1] == b"":
        parts.pop()  # a final separator ends the last record, it does not start one
    out = []
    for i, rec in enumerate(parts):
        if len(rec) > max_bytes:
            return out, f"Some(TooLong {{ index: {i}, limit: {max_bytes} }})"
        if i == max_records:
            return out, f"Some(TooManyRecords {{ limit: {max_records} }})"
        out.append(rec)
    return out, "None"


def seeded_keys(records, salt):
    keys = set()
    for rec in records:
        try:
            text = rec.decode()
        except UnicodeDecodeError:
            continue
        if hashlib.sha256(f"{salt}:{text}".encode()).digest()[2] % 2 == 0:
            keys.add(text)
    return keys


def predict(r, seen):
    data, sep = bytes.fromhex(r["input"]), r["sep"]
    secret = bytes.fromhex(r["secret"])
    records, stopped = frame(data, sep, r["max_records"], r["max_bytes"])
    # The cache is seeded from every record in the input, including ones past a limit.
    all_records = data.split(bytes([sep]))
    # A seeded answer: p 0.9 (noul), option c with p 0.9 (choice), score 2.
    seed = (4, "c")
    cached = {t: seed for t in seeded_keys(all_records, r["run"])} if r["seeded"] else {}
    kind = r["kind"]
    out, split, rej = bytearray(), bytearray(), bytearray()
    calls, selected, rejected = 0, 0, 0
    s = bytes([sep])
    for start in range(0, len(records), r["window"]):
        win = records[start:start + r["window"]]
        asked = {}
        for rec in win:
            try:
                text = rec.decode()
            except UnicodeDecodeError:
                continue
            if rec != secret and text not in cached and text not in asked and not r["replay"]:
                asked[text] = outcome(r["run"], text)
        calls += len(asked)
        for rec in win:
            try:
                text = rec.decode()
                reason = "secret" if rec == secret else None
            except UnicodeDecodeError:
                text, reason = None, "not-utf8"
            p = None
            if reason is None:
                if text in cached:
                    p = cached[text]
                elif r["replay"]:
                    reason = "replay-miss"
                else:
                    o = asked[text]
                    if o[0] == "fault":
                        reason = "fault:Transport"
                    elif o[0] == "malformed":
                        reason = "malformed"
                    elif o[2] != MODEL:
                        reason = "wrong-model"
                    else:
                        p = o[1]
                        cached[text] = p
            seen.add((KINDS[kind], reason or "answered", r["split"]))
            if reason:
                rejected += 1
                rej += reason.encode() + b"\t" + rec + s
                continue
            k, label = p
            if kind == 0:  # keep when p > 0.5; -v selects the drops
                keep = float(P[k]) > 0.5
                sel = keep != r["invert"]
                selected += sel
                if r["probability"]:
                    out += P[k].encode() + b"\t" + rec + s
                elif sel:
                    out += rec + s
            elif kind == 1:  # every answered record is labelled
                selected += 1
                if r["split"]:
                    split += label.encode() + b"\t" + rec + s
                elif r["probability"]:
                    out += P[k].encode() + b"\t" + label.encode() + b"\t" + rec + s
                else:
                    out += label.encode() + b"\t" + rec + s
            else:  # every answered record is scored; --emit p changes nothing
                selected += 1
                out += SCORES[k].encode() + b"\t" + rec + s
    code = 2 if stopped != "None" or rejected else (0 if selected else 1)
    return out.hex(), split.hex(), rej.hex(), code, calls, stopped


def main(path):
    n = bad = 0
    seen = set()
    for line in open(path):
        r = json.loads(line)
        got = (r["stdout"], r["split_out"], r["rejects"], r["exit"], r["calls"], r["stopped"])
        want = predict(r, seen)
        n += 1
        if got != want:
            bad += 1
            if bad <= 5:
                names = ("stdout", "split", "rejects", "exit", "calls", "stopped")
                diff = {k: (g, w) for k, g, w in zip(names, got, want) if g != w}
                print(f"run {r['run']}: {diff}")
    print(f"model: {n} runs, {bad} differ")
    need = {(k, o, False) for k in KINDS for o in OUTCOMES}
    need |= {("choice", o, True) for o in OUTCOMES}
    missing = sorted(need - seen)
    if missing:
        print(f"model: never exercised: {missing}")
    sys.exit(1 if bad or n == 0 or missing else 0)


if __name__ == "__main__":
    main(sys.argv[1])
