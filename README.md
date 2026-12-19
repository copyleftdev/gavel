# gavel: pipes that judge

For fifty years Unix tools have handled text flawlessly and understood none of it. `grep`
matches, `sort` orders, `comm` compares, `find` walks, but none of them can say whether a
line is a failure, what kind of ticket a message is, or how urgent an alert is.

gavel adds the missing stage: judgment. Its command, `jif` ("judge if"), works like `grep`,
except that it asks [Jev](https://typesafe.ai) a question about each record instead of
matching a pattern. Jev only judges. Framing, sorting, counting, splitting and archiving stay
with the tools around it, and `jif` keeps their discipline:
- bytes in, bytes out, input order kept, grep's exit codes;
- hard limits you must state;
- fails closed: a bad answer never passes a record;
- receipts for every decision;
- pipelines that can be sealed and replayed offline, byte for byte.

```sh
journalctl -b | jif --max-records 5000 --max-bytes 2000 "is this line a hardware fault?" | sort | uniq -c
find . -name '*.log' -print0 | jif -z --file --max-records 500 --max-bytes 8000 "contains a stack trace?" | xargs -0 tar czf hits.tgz
jif --emit p --max-records 1000 --max-bytes 500 "is the customer angry?" < tickets.txt | sort -rn | head
jif --max-records 1000 --max-bytes 500 --choice 'bug=A defect report' --choice 'ask=A feature request' \
    --choice 'other=Anything else' "what is this ticket?" < tickets.txt | cut -f1 | sort | uniq -c
jif --max-records 1000 --max-bytes 500 --split triage/ --choice 'bug=...' --choice 'ask=...' "what is this ticket?" < tickets.txt
jif --max-records 1000 --max-bytes 500 --score routine --score 'worth a look' --score urgent \
    "how urgent is this?" < alerts.txt | sort -rn | head
```

## Three kinds of question

| Kind | Flags | Prints |
|---|---|---|
| yes/no (default) | `--yes TEXT`, `--no TEXT` (optional), `-v` | the records Jev answers yes to, as `grep` does. `--emit p` prints `p<TAB>record` for every record. |
| choice | `--choice NAME=TEXT`, repeated (1–255 options) | `label<TAB>record`. `--emit p` adds the chosen option's probability. `--split DIR` appends each record to `DIR/NAME` instead; those files must not exist yet. |
| score | `--score TEXT`, repeated (1–10 levels, lowest first) | `score<TAB>record`, where the score runs from 0 to the number of levels minus 1 |

## What was measured

Every claim below passed a gate written down before the data was read. The gates were
pre-registered, the held-out data was sealed by sha256, and every threshold has a stated
source.

**Against grep** (F1 on sealed held-out sets of 2,000 BGL, 2,000 HDFS and 772 SMS records;
the regex was written on separate data with the labels in view):

| data | grep F1 | jif F1 |
|---|---|---|
| HDFS block logs (multi-line records, failures that show as a missing step) | 0.898 | **0.962** |
| SMS spam (meaning in free text) | 0.937 | **0.966** |
| BGL alerts (a fixed vocabulary of message types) | **0.963** | 0.889 |

Use `jif` when grep can't see the answer. On known vocabularies, put grep first
(`grep -vE '<known noise>' | jif ...`). At low base rates, use `--emit p` and take the top of
`sort -rn` rather than trusting p > 0.5.

**Against Claude Haiku 5.5**, on the same records, `jif` was 2.4× cheaper and 4.6× faster
per record. That is about $0.05 per 1,000 short records.

**Stability:**
- Asking again changes 0.17% of yes/no decisions.
- Reversing the order of `--choice` options changed 0.4% and 1.4% of labels on two sets.
  Asking again in the same order changed 0.2% and 0.8%.

**Engineering:**
- `make check` runs a 5,000-run seeded simulation of the engine against a fake Jev that
  faults, sends malformed answers and answers as the wrong model. An independent Python model
  of the contract (`tools/model.py`) must predict every output byte, exit code and call count.
- `cargo mutants` on the core leaves no surviving mutant.

## Sealed pipelines

`tools/jifseal DIR` runs `DIR/pipeline.sh`, which calls jif as `$JIF`, once live on an empty
tape of answers. It writes `rerun.sh` and sha256 manifests of every input and output.
`rerun.sh` replays the whole pipeline with no key and no network and checks every byte.

```sh
JIF_LIVE='jif --key-file path/to/typesafe.env' tools/jifseal DIR   # seal your own pipeline
make demo     # rebuild the demo's inputs from LogHub and replay it offline
```

**The demo, "Which HDFS blocks went wrong, and how?"**, lives in `demo/hdfs`:
1. `find | sort -z | jif -z --file` keeps the blocks whose life went wrong.
2. `comm` scores them against LogHub's labels.
3. `jif --choice --split` files each failure by kind.
4. `wc` and `sort` write the report.

On 400 blocks it found 98 of the 100 anomalies with 5 false alarms (F1 0.966). It filed the
failures under deletion 48, never-stored 18, write-failed 17, replication 16 and other 4.

The seal reruns byte for byte inside `bwrap --unshare-net`, with an empty environment, and
`strace` sees no socket calls. Changing one input byte, one taped answer or the pipeline makes
the rerun fail. So does a missing answer: `jif --replay` refuses it.

The demo ships no log data. `make demo` downloads LogHub's HDFS_v1 (187 MB) from Zenodo, checks
its sha256 and rebuilds the 400 blocks, and `MANIFEST.in` proves they are byte for byte the
blocks that were sealed. The project was called jevbin when the demo was sealed, and a comment
in the sealed `pipeline.sh` still says so. Data by [Loghub](https://github.com/logpai/loghub);
see [`demo/hdfs/NOTICE.md`](demo/hdfs/NOTICE.md) for its notice and citations.

## Network diagnosis: where jif helps and where it doesn't

Diagnosing a network is a pipeline too: collectors gather evidence, and something has to read
it. We measured jif as that reader on a fault lab. Docker containers break their own network
in a known way, and `tools/netlab/collect.sh` gathers the evidence on the client: `ip`,
`ping`, `dig` and `curl -v`. The collector is plain `sh` and runs on a real host as is. The
label for each run is the fault that was injected.

| Test (held-out, sealed) | grep/awk rules | with jif |
|---|---|---|
| 8 textbook causes (link, routing, DNS, loss, latency, refused, filtered, healthy), jif alone | **64/64** | 60/64 |
| 5 kinds the rules were never written for, plus healthy hosts and known controls: rules first, jif judges each verdict | 46/62 | 47/62 |
| Review queue on a new seed: wrong rules verdicts among the 19 least confident of 30 | random order ≈ 10/16 | **15/16** |

What we take from it:
- **On faults you can name, write the rule.** grep and awk were perfect on the textbook
  causes they were written for.
- **A catch-all with a clear definition of "working" catches loud new faults:** an HTTP 503,
  a slow app, TLS spoken to a plain port.
- **jif's value was in doubting the rules.** An MTU black hole looks like "filtered" to the
  rules, and a wrong DNS answer looks like "routing". Asked whether each verdict holds, jif
  rarely said no at p > 0.5 (3 of 16). But its p ranked the rules' 16 wrong verdicts among
  its 19 least confident, out of 30. That was read after the fact, so we tested it again on a
  new sealed seed, with the queue size fixed in advance: the 19 least confident of 30 held 15
  of the 16 wrong verdicts, where a random queue would hold about 10 (P ≈ 0.0003). So use
  `--emit p` and review the least-confident verdicts first, rather than trusting p > 0.5.
- **The cost.** jif's check wrongly doubted 2 of 14 right verdicts, and it never raised a
  false alarm on a healthy host.
- **Settle firewall REJECT with a rule.** A REJECT that curl reports as `No route to host`
  reads as a routing fault, and jif misread it in every round. Where you can tell it apart
  (the gateway and the service answer ping, the route table is clean), decide it with a rule
  before asking jif.

Both runs used Claude-written fault kinds, questions and rules. The claim covers these lab
faults, not field accuracy.

**The demo, "Which hosts can't reach the service, and is the rules' diagnosis right?"**, lives
in `demo/netdiag`. Its 62 evidence bundles ship with it:
The sealed comments call the two tests M4 and M4b, their internal names.

1. `rules.sh` labels every host.
2. `jif -z` asks of every rules-healthy host whether the service really works, and of every
   other host whether the rules' cause explains its evidence. A "no" escalates the host.
3. `awk` cuts each escalated host into its probes, and `jif -z` keeps the failing ones.
4. `sort`, `join` and `paste` write the report.

```sh
make netdiag    # replay it offline: no key, no network, every output byte checked
docker build -t gavel-netlab:1 tools/netlab && python3 tools/netlab/lab.py 1 2 runs-out m4b   # your own lab runs
```

## Contract

- Exit codes as grep: **0** something selected (or labelled, or scored), **1** nothing, **2**
  any error. A refused record counts as an error.
- **Fail closed.** A refusal, fault, malformed answer or answer from another model never
  passes a record. It goes to `--rejects` (default stderr) as `reason<TAB>record`.
- **Limits are required:** `--max-records` and `--max-bytes`. Exceeding either stops the run
  with exit 2, and no call is made past it.
- **Output keeps input order**, with `--jobs` calls in flight (default 8).
- **Secrets stay home.** A record that looks like it holds a key, token or password is
  refused before sending.
- **The model is pinned** to `jev-1.14.0`, the one that was measured. An answer from another
  model is refused.
- **`--cache FILE`** stores answers by the SHA-256 of the exact request. A rerun asks only for
  what is new, and an interrupted run resumes.
- **`--replay`** uses the cache only and never opens a socket.
- **`--receipt FILE`** writes TSV: sha256(record), value, decision, model, request hash. The
  value is p for yes/no and choice, or the score. The decision is `keep`, `drop`,
  `choice:NAME` or `score`.
- If the reader goes away (`| head`), `jif` stops calling Jev.

The key is read from `TYPESAFE_API_KEY` or from `--key-file FILE` (a `TYPESAFE_API_KEY=` line).

## Build and check

```sh
cargo build --release -p gavel-cli   # builds the jif command
make check     # fmt, clippy (pedantic, no unwrap/panic/indexing), tests, 5,000-run simulation
make mutants   # cargo-mutants on the core
```

`crates/gavel-core` is the pure engine and has no network code. `crates/gavel-cli` is `jif`,
built on the published, unmodified [`hoa`](https://crates.io/crates/hoa) crate.

## Independence

gavel is an independent project. It reaches Jev, TypeSafe's System One model, through the
open-source [hoa](https://github.com/copyleftdev/hoa-rs) crates. TypeSafe didn't write gavel
and doesn't endorse or support it.

## License

MIT OR Apache-2.0, at your option.
