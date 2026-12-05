#!/bin/bash
# Adds a 4th copy of h1 to each engine's big PST (fixed random stream and clock), then compares the files.
cd /f/Antigravity/OpenOutlookRust
export OPST_TEST_RANDOM=1 OPST_TEST_NOW=1767225600
for e in rs c; do
  s=$(date +%s)
  ./target/release/pstop.exe $e F:/PSTWork/big/big_$e.pst "reopen;xtree,F:/PSTWork/h1_orig.pst,ipm,h1 copy 4" > F:/PSTWork/big/grow_$e.log 2>&1
  echo "$e grow: $(( $(date +%s) - s ))s, $(stat -c %s F:/PSTWork/big/big_$e.pst) bytes"
done
cmp F:/PSTWork/big/grow_rs.log F:/PSTWork/big/grow_c.log && echo "grow logs identical"
cmp F:/PSTWork/big/big_rs.pst F:/PSTWork/big/big_c.pst && echo "files byte-identical"
cat F:/PSTWork/big/grow_rs.log
