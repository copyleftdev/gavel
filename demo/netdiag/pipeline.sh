#!/bin/sh
# Rules first, jif for what they leave.  (gavel netdiag, M4b)
#
# runs/ holds one evidence bundle per host (tools/netlab/collect.sh). rules.sh, the grep/awk
# diagnosis frozen in M4, labels every host. jif then judges each label: a host the rules call
# healthy is asked whether the service really works; a host the rules gave a cause is asked
# whether that cause explains everything in its evidence. A "no" escalates the host to a
# person, with the probes that failed. $JIF is jif plus where its answers come from.
set -eu
: "${JIF:?set JIF}"
# jif exits like grep: 1 means nothing selected, which is an answer here, not an error.
export LC_ALL=C
rm -rf out
mkdir -p out

HOST='Here is the network evidence from one host: its interfaces, routes and resolver, pings to the gateway and the resolver, a DNS lookup of the service name, a ping to the service and an HTTP request to it.'

# The M4 cause definitions, word for word.
define() {
  case $1 in
    link) echo 'A network interface is down or has no carrier, so nothing on the network works.' ;;
    routing) echo 'The interface is up but the route to the service is missing, unreachable or prohibited.' ;;
    dns) echo 'The network works but the service name does not resolve: the lookup times out, is refused, fails or returns no address.' ;;
    loss) echo 'Packets are being lost: pings show packet loss, and requests may be slow or fail.' ;;
    latency) echo 'Packets get through but slowly: pings show high round-trip times with little or no loss.' ;;
    refused) echo 'The service host is reachable but nothing accepts the connection: connection refused.' ;;
    filtered) echo 'The service host answers ping, but connections to the service port are blocked: they time out or are rejected.' ;;
  esac
}

# 1. Rules label every host.
find runs -type f -name '*.txt' | sort | xargs sh rules.sh > out/rules.tsv

# 2. jif judges each label. One record per host: its id, the rules' verdict, its evidence.
awk -F'\t' '$2 == "healthy" { print $1 }' out/rules.tsv | while IFS= read -r h; do
  printf 'host %s\n\n' "$h"; cat "runs/$h.txt"; printf '\0'
done \
  | $JIF -z --max-records 200 --max-bytes 8192 \
      --yes 'Everything works: the name resolves, pings reply with no loss at local-network latency, and the HTTP request gets a successful response (status 2xx or 3xx) within 1 second, with no error.' \
      --no 'Something fails, errors or is degraded anywhere in the evidence, including the HTTP request: an error status, an error message, a timeout, or a response that takes 1 second or more.' \
      "$HOST The rules found nothing wrong. Does the service really work from this host?" \
  > out/healthy.ok || [ $? -eq 1 ]

awk -F'\t' '$2 != "healthy" { print $1, $2 }' out/rules.tsv | while read -r h c; do
  printf 'host %s\nrules diagnosis: %s: %s\n\n' "$h" "$c" "$(define "$c")"; cat "runs/$h.txt"; printf '\0'
done \
  | $JIF -z --max-records 200 --max-bytes 8192 \
      --yes 'The diagnosis holds: every claim in its description is shown by the evidence, nothing in the evidence contradicts any of its claims, and it explains every failure.' \
      --no 'The diagnosis does not hold: some claim in its description is contradicted by the evidence or not shown in it, or a failure is left that it does not explain.' \
      "$HOST Rules have diagnosed the problem, as stated above the evidence. Read the diagnosis description claim by claim and check each claim against the evidence. Does the diagnosis hold?" \
  > out/cause.ok || [ $? -eq 1 ]

# 3. The verdict per host: the rules' label if jif upheld it, otherwise "escalate".
cat out/healthy.ok out/cause.ok | tr '\0' '\n' | awk '/^host / { print $2 }' | sort > out/upheld
awk -F'\t' 'NR == FNR { ok[$1] = 1; next } { printf "%s\t%s\n", $1, ($1 in ok) ? $2 : "escalate" }' \
  out/upheld out/rules.tsv > out/diagnosis.tsv

# 4. For each escalated host, the probes that failed: what a person reads first.
awk -F'\t' '$2 == "escalate" { print $1 }' out/diagnosis.tsv | while IFS= read -r h; do
  awk -v host="$h" '
    /^### / { if (rec != "") printf "%s%c", rec, 0; rec = "host " host "\n" $0; next }
    { rec = rec "\n" $0 }
    END { if (rec != "") printf "%s%c", rec, 0 }' "runs/$h.txt"
done \
  | $JIF -z --max-records 2000 --max-bytes 4096 \
      --yes 'The probe failed, errored, timed out, lost packets, was slow, returned an error status, or shows something that does not look right.' \
      --no 'The probe succeeded normally, or the section only lists configuration that looks correct.' \
      'Here is one probe from a network check of one host. Does this probe show a failure, an error or anything wrong?' \
  > out/evidence || [ $? -eq 1 ]

# 5. Report.
{
  printf 'hosts checked      %s\n' "$(wc -l < out/rules.tsv)"
  printf 'rules upheld       %s\n' "$(awk -F'\t' '$2 != "escalate"' out/diagnosis.tsv | wc -l)"
  printf 'escalated          %s\n' "$(awk -F'\t' '$2 == "escalate"' out/diagnosis.tsv | wc -l)"
  printf '\ndiagnosis\n'
  cut -f2 out/diagnosis.tsv | sort | uniq -c | sort -k1,1nr -k2,2
  printf '\nescalated host  rules said  failing probes\n'
  join -t "$(printf '\t')" out/rules.tsv out/diagnosis.tsv | awk -F'\t' '$3 == "escalate" { print $1, $2 }' \
    | while read -r h c; do
        probes=$(tr '\0' '\n' < out/evidence | awk -v h="host $h" '$0 == h { getline; sub(/^### /, ""); print }' | paste -sd, -)
        printf '%s    %-10s  %s\n' "$h" "$c" "$probes"
      done
} > out/REPORT.txt
cat out/REPORT.txt
