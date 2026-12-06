#!/bin/bash
# big_ops on copies of the big PST with REAL random IDs (no OPST_TEST_RANDOM), the result must check clean.
cd /f/Antigravity/OpenOutlookRust
unset OPST_TEST_RANDOM OPST_TEST_NOW
S="fcreate,ipm,Lab;copy,p:Lab,m:p:h2 copy/Amex:0:20;copy,p:Lab,m:p:h1 copy 1/Amazon:0:20;move,p:Lab,m:p:h1 copy 3/Amazon/Vine:0:10;copy,p:Lab,m:p:h1 copy 4/Amazon/Vine:0:20;move,p:h1 copy 4,m:p:h1 copy 4/Read:0:30;delete,m:p:h1 copy 4/Banks:0:10;state,0,2,m:p:Lab:0:15;delete,m:p:Lab:0:5;purge,m:p:Lab:0:3;import,p:Lab,5;fdelete,p:h1 copy 2/Banks;fpurge,p:h1 copy 2/Comcast;frename,p:h2 copy,h2 renamed;fdelete,p:h1 copy 4/Hobbies;fmove,p:h1 copy 2/Read,p:Lab;xcopy,F:/PSTWork/h2_orig.pst,p:Lab,m:p:Sent:0:50;fix,1;reopen;check"
f=F:/PSTWork/big/real_rs.pst
rm -f $f; cp F:/PSTWork/big/big_rs.pst $f; chmod u+w $f
./target/release/pstop.exe $f "$S" > F:/PSTWork/big/ops_rs.log 2>&1
echo "$(grep -c 'Err' F:/PSTWork/big/ops_rs.log) errors; $(grep '^check' F:/PSTWork/big/ops_rs.log | tail -1 | cut -c1-60)"
