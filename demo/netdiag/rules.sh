#!/bin/sh
# rules.sh BUNDLE...: the baseline. A diagnosis by grep and awk, written on the dev set only,
# the way a careful engineer would write it in an hour. Prints "id<TAB>class" per bundle;
# class is one of healthy link routing dns loss latency refused filtered.
export LC_ALL=C
for f in "$@"; do
  awk -v id="$(basename "$f" .txt)" '
    /^### / { sec = substr($0, 5) }
    sec == "interfaces" && $1 ~ /^eth/ && ($2 == "DOWN" || /NO-CARRIER/) { link = 1 }
    sec == "routes" && /^(unreachable|prohibit|blackhole) / { route = 1 }
    /\(no default route\)/ { route = 1 }
    /Network is unreachable/ { route = 1 }
    sec ~ /ping|gateway|reachable/ && /packets transmitted/ {
      for (i = 1; i <= NF; i++) if ($i ~ /%$/) { p = $i + 0; if (p > 0 && p < 100) loss = 1 }
    }
    sec == "target ping" && /^rtt/ { split($4, r, "/"); if (r[2] + 0 > 50) slow = 1 }
    sec == "target ping" && /packets transmitted/ && / 0% packet loss/ { pingok = 1 }
    sec == "name lookup" && /(timed out|SERVFAIL|NXDOMAIN|REFUSED|no servers could be reached|connection refused)/ { dns = 1 }
    sec == "name lookup" && /ANSWER SECTION/ { answer = 1 }
    sec == "http" && /Connection refused/ { refused = 1 }
    sec == "http" && /(timed out|No route to host)/ { stuck = 1 }
    END {
      c = "healthy"
      if (link) c = "link"
      else if (route) c = "routing"
      else if (loss) c = "loss"
      else if (dns || !answer) c = "dns"
      else if (slow) c = "latency"
      else if (refused) c = "refused"
      else if (stuck && pingok) c = "filtered"
      else if (stuck) c = "routing"
      printf "%s\t%s\n", id, c
    }' "$f"
done
