#!/bin/bash
# Adds a 4th copy of h1 to the big PST (fixed random stream and clock), then checks it.
cd /f/Antigravity/OpenOutlookRust
export OPST_TEST_RANDOM=1 OPST_TEST_NOW=1767225600
F=F:/PSTWork/big/big_rs.pst
s=$(date +%s)
./target/release/pstop.exe $F "reopen;xtree,F:/PSTWork/h1_orig.pst,ipm,h1 copy 4" > F:/PSTWork/big/grow_rs.log 2>&1
echo "grow: $(( $(date +%s) - s ))s, $(stat -c %s $F) bytes"
echo "check: $(./target/release/pstop.exe $F 'ro;check' | head -1 | cut -c1-60)"
cat F:/PSTWork/big/grow_rs.log
