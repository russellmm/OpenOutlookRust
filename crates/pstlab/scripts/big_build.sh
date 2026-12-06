#!/bin/bash
# Builds the >8 GB test PST (h1 x3 + h2; big_grow.sh adds a 4th h1) with a fixed random stream and clock, then checks it.
cd /f/Antigravity/OpenOutlookRust
export OPST_TEST_RANDOM=1 OPST_TEST_NOW=1767225600
S="create,Big PST;xtree,F:/PSTWork/h1_orig.pst,ipm,h1 copy 1;xtree,F:/PSTWork/h1_orig.pst,ipm,h1 copy 2;xtree,F:/PSTWork/h1_orig.pst,ipm,h1 copy 3;xtree,F:/PSTWork/h2_orig.pst,ipm,h2 copy"
F=F:/PSTWork/big/big_rs.pst
rm -f $F
s=$(date +%s)
./target/release/pstop.exe $F "$S" > F:/PSTWork/big/build_rs.log 2>&1
echo "build: $(( $(date +%s) - s ))s, $(stat -c %s $F) bytes"
echo "check: $(./target/release/pstop.exe $F 'ro;check' | head -1 | cut -c1-60)"
