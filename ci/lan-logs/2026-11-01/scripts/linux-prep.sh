#!/usr/bin/env bash
# LAN Linux leg prep: extract the 129c276 tree and check it against the commit's blob ids.
set -u
cd ~/fotella-ci/lan || exit 2
echo "tarball bytes: $(stat -c %s fotella-129c276.tgz)"
tar -xzf fotella-129c276.tgz -C src; echo "tar exit $?"
echo "files: $(find src -type f | wc -l)  listing rows: $(wc -l < ls-tree.txt)"
cut -d' ' -f2- ls-tree.txt > paths.txt
cut -d' ' -f1 ls-tree.txt > want.txt
(cd src && git hash-object --no-filters --stdin-paths < ../paths.txt) > got.txt
echo "hash-object exit $?"
if diff -q want.txt got.txt > /dev/null; then echo "INTEGRITY: all $(wc -l < want.txt) blob ids match"; else echo "INTEGRITY: MISMATCH"; paste -d' ' want.txt got.txt paths.txt | awk '$1!=$2' | head; fi
