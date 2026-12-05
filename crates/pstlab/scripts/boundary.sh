#!/bin/bash
# Size-boundary test: grows one PST (Rust engine, real random IDs) by copying h1's folders in 200-message chunks, one process per
# chunk, and saves a snapshot the first time the file reaches each size point (MiB): just under / over 2 GiB and 4 GiB, then every
# ~500 MB, plus just under / over 8 GiB. Each snapshot is checked by both engines (read-only). Run ScanPST on the snapshots.
cd /f/Antigravity/OpenOutlookRust
unset OPST_TEST_RANDOM OPST_TEST_NOW
D=F:/PSTWork/boundary
F=$D/grow.pst
H1=F:/PSTWork/h1_orig.pst
POINTS=(1900 2100 3950 4150 4600 5100 5600 6100 6600 7100 7600 8050 8250 8600 9100 9600 10100)
mkdir -p $D
rm -f $D/*.pst $D/*.log
E=./target/release/pstop.exe
$E rs $F "create,Boundary" > $D/grow.log 2>&1
pi=0
size() { stat -c %s $F; }
snap() {
  local p=$1 s=$(size)
  local n=$D/snap_${p}MiB.pst
  cp $F $n
  local rs=$($E rs $n 'ro;check' | head -1 | grep -o 'problems: [0-9]*' | head -1)
  local c=$($E c $n 'ro;check' | head -1 | grep -o 'problems: [0-9]*' | head -1)
  echo "snapshot ${p}MiB: $s bytes ($(( s / 1048576 )) MiB); rs check $rs; c check $c" | tee -a $D/summary.log
}
for pass in 1 2 3 4; do
  while IFS=$'\t' read -r cnt path; do
    path=${path%$'\r'}
    name="$pass ${path//\//_}"
    $E rs $F "reopen;fcreate,ipm,$name" >> $D/grow.log 2>&1
    for (( st = 0; st < cnt; st += 200 )); do
      n=$(( cnt - st < 200 ? cnt - st : 200 ))
      out=$($E rs $F "reopen;xcopy,$H1,p:$name,m:p:$path:$st:$n" 2>&1)
      echo "$out" >> $D/grow.log
      echo "$out" | grep -q "Err\|bad" && echo "ERROR at pass $pass $path $st: $out" | tee -a $D/summary.log
      while (( pi < ${#POINTS[@]} )) && (( $(size) >= ${POINTS[pi]} * 1048576 )); do
        snap ${POINTS[pi]}; pi=$(( pi + 1 ))
      done
      (( pi >= ${#POINTS[@]} )) && break 3
    done
  done < F:/PSTWork/h1_folders.tsv
done
echo "final: $(size) bytes" | tee -a $D/summary.log
