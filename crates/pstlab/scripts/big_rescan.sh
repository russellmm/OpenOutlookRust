#!/bin/bash
# Full rebuild of the >8 GB files with the current engines (big_build + big_grow, byte-identical check), big_ops with real random
# IDs (big_realrand), then ScanPST (analyze only) on a scratch copy of big_rs.pst and on real_{rs,c}.pst.
# Results: F:/PSTWork/big/rescan.log, ScanPST lines in F:/PSTWork/big/scan_results.txt, flagged log lines in scan_flags.txt.
S=/f/Antigravity/OpenOutlookRust/crates/pstlab/scripts
B=F:/PSTWork/big
chmod u+w $B/big_*.pst 2>/dev/null
{ bash $S/big_build.sh; bash $S/big_grow.sh | head -3; bash $S/big_realrand.sh; } 2>&1 | tee $B/rescan.log
chmod a-w $B/big_rs.pst $B/big_c.pst
cp $B/big_rs.pst $B/scan_big.pst; chmod u+w $B/scan_big.pst
for f in scan_big real_rs real_c; do
  powershell -ExecutionPolicy Bypass -File "F:\Antigravity\OpenOutlookRust\crates\pstlab\scripts\run_scanpst.ps1" "F:\PSTWork\big\$f.pst" -Out 'F:\PSTWork\big\scan_results.txt' -TimeoutSec 5400 | head -1 | tee -a $B/rescan.log
  { echo "== $f"; iconv -f cp1252 -t utf-8 $B/$f.log 2>/dev/null | grep '!!\|??'; } >> $B/scan_flags.txt
done
echo "rescan done" | tee -a $B/rescan.log
