#!/bin/bash
# Builds the >8 GB test PST with each engine (own process, fixed random stream and clock), then compares the files.
cd /f/Antigravity/OpenOutlookRust
export OPST_TEST_RANDOM=1 OPST_TEST_NOW=1767225600
S="create,Big PST;xtree,F:/PSTWork/h1_orig.pst,ipm,h1 copy 1;xtree,F:/PSTWork/h1_orig.pst,ipm,h1 copy 2;xtree,F:/PSTWork/h1_orig.pst,ipm,h1 copy 3;xtree,F:/PSTWork/h2_orig.pst,ipm,h2 copy"
for e in rs c; do
  rm -f F:/PSTWork/big/big_$e.pst
  s=$(date +%s)
  ./target/release/pstop.exe $e F:/PSTWork/big/big_$e.pst "$S" > F:/PSTWork/big/build_$e.log 2>&1
  echo "$e build: $(( $(date +%s) - s ))s, $(stat -c %s F:/PSTWork/big/big_$e.pst) bytes"
done
cmp F:/PSTWork/big/build_rs.log F:/PSTWork/big/build_c.log && echo "build logs identical"
cmp F:/PSTWork/big/big_rs.pst F:/PSTWork/big/big_c.pst && echo "files byte-identical"
