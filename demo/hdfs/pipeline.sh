#!/bin/sh
# Which HDFS blocks went wrong, and how?  (jevbin M3 demo, m3/PREREG.md)
#
# GNU tools frame, count and compare. jif does the one thing they cannot: judge. $JIF is jif
# plus where its answers come from: live with a cache (tools/jifseal), or --replay from the
# sealed tape (rerun.sh).
set -eu
: "${JIF:?set JIF}"
export LC_ALL=C
rm -rf out
mkdir -p out/triage

# 1. Judge every block; keep the ones whose life went wrong (M0's frozen HDFS question).
Q='Here are all the log lines of one HDFS block, in order. Did this block'"'"'s life go wrong?'
YES='The block hit an error or exception, failed to write, receive or replicate, was redundantly or wrongly stored, could not be deleted cleanly, or never finished being stored (no '"'"'addStoredBlock: blockMap updated'"'"' line). A request to re-replicate the block ('"'"'ask ... to replicate ... to datanode(s)'"'"') is also a problem sign.'
NO='Normal: allocated, received, stored with blockMap updates, responders terminated. '"'"'Got exception while serving <block> to <client>'"'"' is NOT a problem: it happens on most healthy blocks when a reader disconnects. '"'"'Served block'"'"', '"'"'Verification succeeded'"'"', '"'"'added to invalidSet'"'"' and '"'"'Deleting block'"'"' are also normal housekeeping.'
find blocks -type f -print0 | sort -z \
  | $JIF -z --file --max-records 400 --max-bytes 65536 --yes "$YES" --no "$NO" "$Q" \
  > out/failed.paths

# 2. Compare with LogHub's labels.
tr '\0' '\n' < out/failed.paths | sed 's|^blocks/||' | sort > out/failed.ids
agree=$(comm -12 out/failed.ids truth.ids | wc -l)
extra=$(comm -23 out/failed.ids truth.ids | wc -l)
missed=$(comm -13 out/failed.ids truth.ids | wc -l)

# 3. Sort the failures by how they went wrong, one file per kind.
$JIF -z --file --max-records 400 --max-bytes 65536 --split out/triage \
  --choice 'write-failed=Receiving or writing the block failed: an exception or error while receiving, writing or responding.' \
  --choice 'replication=Copying the block to another node failed, or it was stored redundantly.' \
  --choice 'deletion=Deleting the block or removing it from a node went wrong.' \
  --choice 'never-stored=The block was allocated but never finished being stored (no blockMap update).' \
  --choice 'other=Something else went wrong.' \
  'Here are all the log lines of one HDFS block, in order. Its life went wrong. How?' \
  < out/failed.paths

# 4. Report.
{
  printf 'blocks judged     %s\n' "$(find blocks -type f | wc -l)"
  printf 'judged failed     %s\n' "$(wc -l < out/failed.ids)"
  printf 'LogHub anomalies  %s\n' "$(wc -l < truth.ids)"
  printf 'agree %s, extra %s, missed %s\n' "$agree" "$extra" "$missed"
  awk -v a="$agree" -v e="$extra" -v m="$missed" 'BEGIN {
    p = a / (a + e); r = a / (a + m)
    printf "precision %.3f  recall %.3f  F1 %.3f\n", p, r, 2 * p * r / (p + r) }'
  printf '\nhow they failed\n'
  for f in out/triage/*; do
    printf '%6s  %s\n' "$(tr -cd '\0' < "$f" | wc -c)" "${f##*/}"
  done | sort -k1,1nr -k2,2
} > out/REPORT.txt
cat out/REPORT.txt
