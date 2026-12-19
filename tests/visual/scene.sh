#!/bin/sh
printf '\033[?25l\033[2J\033[H'
printf '  retroTerm    /    signal test    /    01\n\n'
printf '  ┌────────────────────────────────────────────┐\n'
printf '  │ The quick brown fox jumps over a lazy dog. │\n'
printf '  │ 0123456789   !@#$%%^&*    ░▒▓█   λ π Ω      │\n'
printf '  └────────────────────────────────────────────┘\n\n  '
for i in 1 2 3 4 5 6 7; do printf '\033[4%sm      \033[0m ' "$i"; done
printf '\n\n  normal  \033[1mbold\033[0m  \033[4munderline\033[0m  \033[7m inverse \033[0m\n'
exec sleep 30
