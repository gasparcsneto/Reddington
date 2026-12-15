#!/bin/sh
# Run the synthetic embedding qualification with only loopback and mounted assets.
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
archive=$(realpath "${REDDINGTON_TEST_LLAMA_ARCHIVE:?provide the pinned llama.cpp tar.gz}")
weights=$(realpath "${REDDINGTON_TEST_EMBEDDING_GGUF:?provide the pinned embedding GGUF}")

exec bwrap --unshare-net --unshare-pid --die-with-parent --new-session --clearenv \
    --ro-bind /usr /usr --symlink usr/bin /bin --symlink usr/lib /lib --symlink usr/lib64 /lib64 \
    --proc /proc --dev /dev --tmpfs /tmp \
    --ro-bind "$root/tests/local_memory_embedding_probe.py" /probe/tests/local_memory_embedding_probe.py \
    --ro-bind "$root/tests/llama_fixture.py" /probe/tests/llama_fixture.py \
    --ro-bind "$root/tests/test_memory_semantic_search_contract.py" /probe/tests/test_memory_semantic_search_contract.py \
    --ro-bind "$root/tests/test_memory_retention_contract.py" /probe/tests/test_memory_retention_contract.py \
    --ro-bind "$root/tests/test_memory_text_search_contract.py" /probe/tests/test_memory_text_search_contract.py \
    --ro-bind "$root/docs/phase-1/evidence/continuity-006-offline.json" /probe/docs/phase-1/evidence/continuity-006-offline.json \
    --ro-bind "$archive" /input/llama.tar.gz --ro-bind "$weights" /input/model.gguf \
    --setenv PATH /usr/bin:/bin --setenv HOME /tmp --setenv LANG C.UTF-8 --chdir /tmp \
    /usr/bin/python3 -B /probe/tests/local_memory_embedding_probe.py
