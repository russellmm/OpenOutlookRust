#!/bin/bash
# Which operation makes SCANPST report "??Deleting SDO"? Builds one small PST per operation (Rust engine, real random IDs), checks
# it, and scans it with run_scanpst.ps1 (analyze only). Results: F:/PSTWork/sdo/scan_results.txt and each <file>.log.
cd /f/Antigravity/OpenOutlookRust
unset OPST_TEST_RANDOM OPST_TEST_NOW
D=F:/PSTWork/sdo
H1=F:/PSTWork/h1_orig.pst
E=./target/release/pstop.exe
mkdir -p $D; rm -f $D/*
BASE="create,S;fcreate,ipm,A;fcreate,ipm,B;fcreate,p:A,A1;xcopy,$H1,p:A,m:p:TRAVEL/Africa:0:10;xcopy,$H1,p:A/A1,m:p:TRAVEL/Africa:10:10;xcopy,$H1,p:B,m:p:TRAVEL/Africa:20:10"
declare -A V=(
  [base]=""
  [fdelete]=";fdelete,p:A/A1"
  [fdelete2]=";fdelete,p:A/A1;fdelete,p:Deleted Items/A1"
  [fpurge]=";fpurge,p:B"
  [frename]=";frename,p:B,B2"
  [fmove]=";fmove,p:A/A1,p:B"
  [msgops]=";copy,p:B,m:p:A:0:3;move,p:B,m:p:A:3:3;delete,m:p:B:0:2;purge,m:p:B:0:2;state,0,2,m:p:A:0:2;import,p:B,3"
  [fix]=";fix,1"
)
for k in "${!V[@]}"; do
  f=$D/$k.pst
  $E rs $f "$BASE${V[$k]};check" > $D/$k.out 2>&1
  echo "$k: $(grep -c 'Err\|bad' $D/$k.out) errors; $(grep '^check' $D/$k.out | tail -1 | grep -o 'problems: [0-9]*' | head -1)"
done
powershell -ExecutionPolicy Bypass -File "F:\\Antigravity\\OpenOutlookRust\\crates\\pstlab\\scripts\\run_scanpst.ps1" $(for k in "${!V[@]}"; do printf 'F:\\PSTWork\\sdo\\%s.pst ' $k; done) -Out 'F:\PSTWork\sdo\scan_results.txt' -TimeoutSec 300 | grep -v "^ \|^Folders\|^Items\|^$"
for k in "${!V[@]}"; do echo "$k: $(iconv -f cp1252 -t utf-8 $D/$k.log 2>/dev/null | grep '!!\|??' | tr -s ' ' | tr '\n' ' ')"; done
