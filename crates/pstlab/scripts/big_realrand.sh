#!/bin/bash
# big_ops on copies of the big PST with REAL random IDs (no OPST_TEST_RANDOM), each engine; both must check clean.
cd /f/Antigravity/OpenOutlookRust
unset OPST_TEST_RANDOM OPST_TEST_NOW
S="fcreate,ipm,Lab;copy,p:Lab,m:p:h2 copy/Amex:0:20;copy,p:Lab,m:p:h1 copy 1/Amazon:0:20;move,p:Lab,m:p:h1 copy 3/Amazon/Vine:0:10;copy,p:Lab,m:p:h1 copy 4/Amazon/Vine:0:20;move,p:h1 copy 4,m:p:h1 copy 4/Read:0:30;delete,m:p:h1 copy 4/Banks:0:10;state,0,2,m:p:Lab:0:15;delete,m:p:Lab:0:5;purge,m:p:Lab:0:3;import,p:Lab,5;fdelete,p:h1 copy 2/Banks;fpurge,p:h1 copy 2/Comcast;frename,p:h2 copy,h2 renamed;fdelete,p:h1 copy 4/Hobbies;fmove,p:h1 copy 2/Read,p:Lab;xcopy,F:/PSTWork/h2_orig.pst,p:Lab,m:p:Sent:0:50;fix,1;reopen;check"
for e in rs c; do
  f=F:/PSTWork/big/real_$e.pst
  rm -f $f; cp F:/PSTWork/big/big_rs.pst $f; chmod u+w $f
  ./target/release/pstop.exe $e $f "$S" > F:/PSTWork/big/real_$e.log 2>&1
  echo "$e: $(grep -c 'Err' F:/PSTWork/big/real_$e.log) errors; $(grep '^check' F:/PSTWork/big/real_$e.log | tail -1 | cut -c1-60)"
  # cross-check with the other engine
  o=$([ $e = rs ] && echo c || echo rs)
  echo "  checked by $o: $(./target/release/pstop.exe $o $f 'ro;check' | head -1 | cut -c1-60)"
done
