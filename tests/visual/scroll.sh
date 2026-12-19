#!/bin/sh
# Benchmark scene where the whole screen changes all the time.
i=0
while :; do
    i=$((i + 1))
    printf '\033[3%sm%06d the quick brown fox jumps over a lazy dog 0123456789\033[0m\n' $((i % 7 + 1)) "$i"
    [ $((i % 4)) -ne 0 ] || sleep 0.005
done
