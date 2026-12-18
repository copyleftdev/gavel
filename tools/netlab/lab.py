#!/usr/bin/env python3
"""The gavel netlab: break a container's network on purpose and collect the evidence.

    lab.py SEED PER_CLASS OUT    write OUT/runs/<id>.txt (one evidence bundle per run) and
                                 OUT/truth.tsv (id, class, variant); OUT must not exist
    lab.py SEED PER_CLASS OUT m4b
                                 the M4b suite: five fault kinds the M4 rules were never
                                 written for, PER_CLASS each, healthy PER_CLASS, and two runs
                                 of each M4 fault class

Each run starts a fresh server (dnsmasq answering app.lab, an HTTP server on 8080) and a fresh
client on the gavel-netlab Docker network, injects one fault into one of them, and runs
collect.sh in the client: the same collector a real host would run. Nothing touches the host's
own network. Run ids are hashes, so a bundle's name says nothing about its fault.
"""
import hashlib
import random
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
IMAGE, NET, SUBNET, GW = "gavel-netlab:1", "gavel-netlab", "10.77.0.0/24", "10.77.0.1"
SRV, CLI = "10.77.0.2", "10.77.0.10"
DNS_ON = f"dnsmasq --no-resolv --no-hosts --address=/app.lab/{SRV} --listen-address={SRV} --bind-interfaces"
HTTP_ON = f"cd /srv && python3 -m http.server 8080 --bind {SRV} >/dev/null 2>&1 &"


def variants(rng):
    """class -> list of (variant, server setup, client fault)."""
    loss = rng.choice([30, 45, 60])
    delay = rng.choice([150, 250, 400, 800])
    small = rng.choice([5, 10, 20])
    return {
        "healthy": [("clean", "", ""),
                    (f"delay{small}ms", "", f"tc qdisc add dev eth0 root netem delay {small}ms")],
        "link": [("eth0-down", "", "ip link set eth0 down")],
        "routing": [("routes-flushed", "", "ip route flush dev eth0"),
                    ("unreachable-route", "", f"ip route add unreachable {SRV}/32"),
                    ("prohibit-route", "", f"ip route add prohibit {SRV}/32")],
        "dns": [("resolver-down", "nodns", ""),
                ("dead-resolver", "", "echo nameserver 10.77.0.53 > /etc/resolv.conf"),
                ("no-record", "norecord", "")],
        "loss": [(f"loss{loss}", "", f"tc qdisc add dev eth0 root netem loss {loss}%")],
        "latency": [(f"delay{delay}ms", "", f"tc qdisc add dev eth0 root netem delay {delay}ms {delay // 10}ms")],
        "refused": [("server-down", "nohttp", ""), ("wrong-port", "port8081", "")],
        "filtered": [("client-drop", "", "iptables -A OUTPUT -p tcp --dport 8080 -j DROP"),
                     ("server-drop", "drop", ""),
                     ("server-reject", "reject", "")],
    }


NEW = {  # M4b: class -> (variant, server setup, client fault, scheme)
    "app-error": ("http-503", "e503", "", "http"),
    "app-slow": ("slow-2.5s", "slow", "", "http"),
    "mtu": ("mtu-blackhole", "mtu", "", "http"),
    "dns-wrong": ("wrong-address", "wrongdns", "", "http"),
    "tls": ("https-to-http-port", "", "", "https"),
}
PY503 = b"""import http.server as h
class H(h.BaseHTTPRequestHandler):
    def do_GET(s):
        s.send_response(503); s.end_headers(); s.wfile.write(b"service unavailable")
    def log_message(s, *a): pass
h.HTTPServer(("10.77.0.2", 8080), H).serve_forever()
"""
PYSLOW = b"""import functools, http.server as h, time
class H(h.SimpleHTTPRequestHandler):
    def do_GET(s):
        time.sleep(2.5); super().do_GET()
    def log_message(s, *a): pass
h.HTTPServer(("10.77.0.2", 8080), functools.partial(H, directory="/srv")).serve_forever()
"""


def server_cmd(setup):
    if setup in ("e503", "slow", "mtu", "wrongdns", "m4b"):
        import base64
        dns = DNS_ON.replace(f"/app.lab/{SRV}", "/app.lab/10.77.0.99") if setup == "wrongdns" else DNS_ON
        py = {"e503": PY503, "slow": PYSLOW}.get(setup)
        http = (f"echo {base64.b64encode(py).decode()} | base64 -d > /srv/s.py; python3 /srv/s.py &" if py else HTTP_ON)
        fw = ("iptables -A OUTPUT -p tcp --sport 8080 -m length --length 1000:65535 -j DROP;" if setup == "mtu" else "")
        return f"mkdir -p /srv; head -c 65536 /dev/urandom > /srv/big.bin; {fw} {dns}; {http} sleep infinity"
    return server_cmd_m4(setup)


def server_cmd_m4(setup):
    dns = "" if setup == "nodns" else (
        f"dnsmasq --no-resolv --no-hosts --listen-address={SRV} --bind-interfaces;" if setup == "norecord" else DNS_ON + ";")
    http = "" if setup == "nohttp" else (HTTP_ON.replace("8080", "8081") if setup == "port8081" else HTTP_ON)
    fw = {"drop": "iptables -A INPUT -p tcp --dport 8080 -j DROP;",
          "reject": "iptables -A INPUT -p tcp --dport 8080 -j REJECT --reject-with icmp-host-prohibited;"}.get(setup, "")
    return f"mkdir -p /srv; {fw} {dns} {http} sleep infinity"


def sh(*args, check=True, **kw):
    return subprocess.run(args, check=check, capture_output=True, text=True, **kw)


def run_one(setup, fault, url="http://app.lab:8080/", mounts=()):
    sh("docker", "rm", "-f", "gl-srv", "gl-cli", check=False)
    sh("docker", "run", "-d", "--name", "gl-srv", "--network", NET, "--ip", SRV, "--cap-add", "NET_ADMIN",
       IMAGE, "sh", "-c", server_cmd(setup))
    sh("docker", "run", "-d", "--name", "gl-cli", "--network", NET, "--ip", CLI, "--cap-add", "NET_ADMIN",
       "-v", f"{HERE / 'collect.sh'}:/collect.sh:ro", *mounts, IMAGE, "sleep", "infinity")
    sh("docker", "exec", "gl-cli", "sh", "-c", f"echo nameserver {SRV} > /etc/resolv.conf")
    time.sleep(1.0)
    if fault:
        sh("docker", "exec", "gl-cli", "sh", "-c", fault)
    time.sleep(0.5)
    out = sh("docker", "exec", "gl-cli", "sh", "/collect.sh", "app.lab", url, check=False).stdout
    sh("docker", "rm", "-f", "gl-srv", "gl-cli", check=False)
    return out


def main(argv):
    if len(argv) not in (3, 4) or (len(argv) == 4 and argv[3] != "m4b"):
        sys.exit(__doc__)
    seed, per, out = int(argv[0]), int(argv[1]), Path(argv[2])
    if len(argv) == 4:
        return main_m4b(seed, per, out)
    out.mkdir(parents=True)
    (out / "runs").mkdir()
    if sh("docker", "network", "inspect", NET, check=False).returncode:
        sh("docker", "network", "create", "--subnet", SUBNET, "--gateway", GW, NET)
    rng = random.Random(seed)
    plan = []
    for cls in variants(rng):
        for k in range(per):
            v = variants(rng)[cls]
            plan.append((cls,) + v[k % len(v)] if k < len(v) else (cls,) + rng.choice(v))
    rng.shuffle(plan)
    truth = []
    for k, (cls, var, setup, fault) in enumerate(plan):
        rid = hashlib.sha256(f"{seed}:{k}".encode()).hexdigest()[:12]
        (out / "runs" / f"{rid}.txt").write_text(run_one(setup, fault))
        truth.append(f"{rid}\t{cls}\t{var}\n")
        print(f"{k + 1}/{len(plan)} {rid} {cls} {var}", flush=True)
    (out / "truth.tsv").write_text("".join(sorted(truth)))


def main_m4b(seed, per, out):
    out.mkdir(parents=True)
    (out / "runs").mkdir()
    if sh("docker", "network", "inspect", NET, check=False).returncode:
        sh("docker", "network", "create", "--subnet", SUBNET, "--gateway", GW, NET)
    rng = random.Random(seed)
    plan = []
    for cls, (var, setup, fault, scheme) in NEW.items():
        plan += [(cls, var, setup, fault, scheme)] * per
    plan += [("healthy", "clean", "m4b", "", "http")] * per
    for cls, vs in variants(rng).items():
        if cls == "healthy":
            continue
        for k in range(2):
            var, setup, fault = rng.choice(variants(rng)[cls])
            plan.append((cls, var, setup or "m4b", fault, "http"))
    rng.shuffle(plan)
    truth = []
    for k, (cls, var, setup, fault, scheme) in enumerate(plan):
        rid = hashlib.sha256(f"m4b:{seed}:{k}".encode()).hexdigest()[:12]
        if setup not in ("e503", "slow", "mtu", "wrongdns", "m4b"):
            url = f"{scheme}://app.lab:8080/"  # M4 server setups serve /
        else:
            url = f"{scheme}://app.lab:8080/big.bin"
        # The image has no CA bundle; an https run borrows the host's, so that curl gets as far
        # as the handshake and the fault shows, not a missing trust store.
        ca = ("-v", "/etc/ssl/certs/ca-certificates.crt:/etc/ssl/certs/ca-certificates.crt:ro")
        (out / "runs" / f"{rid}.txt").write_text(run_one(setup, fault, url, ca if scheme == "https" else ()))
        truth.append(f"{rid}\t{cls}\t{var}\n")
        print(f"{k + 1}/{len(plan)} {rid} {cls} {var}", flush=True)
    (out / "truth.tsv").write_text("".join(sorted(truth)))


if __name__ == "__main__":
    main(sys.argv[1:])
