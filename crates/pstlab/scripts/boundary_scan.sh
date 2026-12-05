#!/bin/bash
# Scans each boundary snapshot with SCANPST (analyze only) as soon as boundary.sh has written and checked it (its summary.log line),
# until boundary.sh prints "final:". Results: F:/PSTWork/boundary/scan_results.txt, flagged log lines in scan_flags.txt.
D=F:/PSTWork/boundary
done_=" "
while :; do
  fin=$(grep -c '^final:' $D/summary.log 2>/dev/null)
  for s in $(grep -o 'snapshot [0-9]*MiB' $D/summary.log 2>/dev/null | awk '{print $2}'); do
    [[ "$done_" == *" $s "* ]] && continue
    powershell -ExecutionPolicy Bypass -File "F:\\Antigravity\\OpenOutlookRust\\crates\\pstlab\\scripts\\run_scanpst.ps1" "F:\\PSTWork\\boundary\\snap_$s.pst" -Out 'F:\PSTWork\boundary\scan_results.txt' -TimeoutSec 3600 | grep "flagged\|ERROR"
    { echo "== snap_$s"; iconv -f cp1252 -t utf-8 $D/snap_$s.log 2>/dev/null | grep '!!\|??'; } >> $D/scan_flags.txt
    done_="$done_$s "
  done
  [[ "$fin" -ge 1 ]] && [[ $(grep -c 'snapshot' $D/summary.log) -le $(( $(echo $done_ | wc -w) )) ]] && break
  sleep 30
done
echo "all snapshots scanned"
