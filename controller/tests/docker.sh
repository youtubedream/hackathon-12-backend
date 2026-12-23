#!/bin/sh
set -eu
image=${1:-santa-controller:live-dev}
docker run --rm --pull=never --network none --read-only --user 0:0 \
    --security-opt no-new-privileges --cap-drop ALL \
    --cap-add SYS_ADMIN --cap-add NET_ADMIN --cap-add NET_RAW \
    --cap-add SETUID --cap-add SETGID --tmpfs /run/santa:rw,size=8m \
    --memory 96m --entrypoint /usr/local/bin/santa-lab "$image" test
