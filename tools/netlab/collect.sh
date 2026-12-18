#!/bin/sh
# collect.sh NAME URL: gather network evidence on this machine, one bundle on stdout.
#
# Only standard tools (iproute2, iputils, dig, curl), only reads: nothing is changed. Each probe
# is a section that starts with "### " and records the command, its output and its exit code.
# The bundle is what jif judges; nothing here decides anything.
set -u
NAME=${1:?usage: collect.sh NAME URL}
URL=${2:?usage: collect.sh NAME URL}
export LC_ALL=C

probe() {
  title=$1; shift
  printf '### %s\n$ %s\n' "$title" "${SHOWN:-$*}"
  out=$("$@" 2>&1); rc=$?
  printf '%s\n' "$out" | head -n 40
  printf 'exit %s\n\n' "$rc"
}

gw=$(ip route show default 2>/dev/null | awk '{ for (i = 1; i < NF; i++) if ($i == "via") { print $(i + 1); exit } }')
ns=$(awk '$1 == "nameserver" { print $2; exit }' /etc/resolv.conf 2>/dev/null)

probe 'interfaces' ip -br link
probe 'addresses' ip -br addr
probe 'routes' ip route
probe 'resolver' grep -E '^(nameserver|search|options)' /etc/resolv.conf
if [ -n "$gw" ]; then probe 'gateway' ping -n -c 6 -i 0.2 -W 1 "$gw"
else printf '### gateway\n(no default route)\n\n'; fi
if [ -n "$ns" ]; then probe 'resolver reachable' ping -n -c 6 -i 0.2 -W 1 "$ns"; fi
probe 'name lookup' dig +time=2 +tries=1 +nocmd +nostats "$NAME"
probe 'target ping' ping -n -c 10 -i 0.2 -W 1 "$NAME"
# -v for the connect lines: they tell "Connection refused" from "No route to host", which the
# summary line alone does not.
http_check() {
  out=$(curl -sS -v -o /dev/null -m 4 -w 'http %{http_code} connect %{time_connect}s first-byte %{time_starttransfer}s total %{time_total}s\n' "$1" 2>&1); rc=$?
  printf '%s\n' "$out" | grep -E '^(\* (Trying|Connected|connect to|Failed|Could not|Connection timed)|curl:|http )'
  return $rc
}
SHOWN="curl -sS -v -m 4 $URL" probe 'http' http_check "$URL"
unset SHOWN
if command -v journalctl >/dev/null 2>&1 && journalctl -k -n 1 >/dev/null 2>&1; then
  probe 'kernel network log' sh -c "journalctl -k --since '-15 min' -o short-monotonic --no-pager | grep -iE 'link|eth|wlan|carrier|dhcp|net' | tail -n 20"
fi
