#!/bin/bash
# prints parse-tree shape without offsets/trivia/commas
bin/togi parse "$1" 2>/dev/null | sed -E 's/@[0-9]+\.\.[0-9]+//; s/^( *)[0-9]+: /\1/; s/ \[[^]]*\] \[[^]]*\]$//' | grep -v 'COMMA\|(empty)'
