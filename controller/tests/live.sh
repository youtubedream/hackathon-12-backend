#!/bin/sh
# Exercise the same agent as Kubernetes with a read-only, live-mounted directory.
set -eu
image=${1:-santa-controller:live-dev}
bin=${CONTROLLER_BIN:-target/debug/santa-controller}
dir=$(mktemp -d)
cp src/topology.json "$dir/topology.json"
cid=
cleanup() {
    if [ -n "$cid" ]; then docker stop --time 3 "$cid" >/dev/null || true; fi
    rm -f "$dir/topology.json" "$dir/expected" "$dir/observed"
    rmdir "$dir"
}
trap cleanup EXIT
cid=$(docker run --rm -d --pull=never --network none --read-only --user 0:0 \
    --security-opt no-new-privileges --cap-drop ALL \
    --cap-add SYS_ADMIN --cap-add NET_ADMIN --cap-add NET_RAW \
    --cap-add SETUID --cap-add SETGID --tmpfs /run/santa:rw,size=16m \
    --mount "type=bind,source=$dir,target=/etc/santa,readonly" \
    --memory 96m --entrypoint /usr/local/bin/santa-lab "$image" run)
agent() { docker exec "$cid" /usr/local/bin/santa-lab "$@"; }
edit() {
    echo "$@"
    "$bin" file "$dir/topology.json" "$@" > "$dir/expected"
    tries=0
    until agent ready 2>/dev/null && agent topology > "$dir/observed" && cmp -s "$dir/expected" "$dir/observed"; do
        tries=$((tries+1))
        if [ "$tries" -ge 50 ]; then docker logs "$cid"; exit 1; fi
        sleep 0.2
    done
}
original() {
    docker exec "$cid" sh -ec 'for n in child router api; do cat "/run/santa/$n.pid"; echo; done'
}
edit show
before=$(original)
edit add router north
edit add child yuki api 絵本
edit connect branch north router
edit connect snow north yuki
docker exec "$cid" test -s /run/santa/captures/yuki/delivery.json
edit disconnect snow
docker exec "$cid" sh -ec 'test "$(nsenter -t "$(cat /run/santa/yuki.pid)" -n ip -o link show | wc -l)" -eq 1'
edit connect snow north yuki
edit remove north
edit remove yuki
edit add api shop 9090
edit add child leo shop train
edit connect direct leo shop
docker exec "$cid" test -s /run/santa/captures/leo/delivery.json
edit remove shop
edit remove leo
test "$(original)" = "$before"
test "$(docker logs "$cid" 2>&1 | grep -c '^delivered child=yuki ')" = 1
test "$(docker logs "$cid" 2>&1 | grep -c '^delivered child=child ')" = 1
echo "OK: live link updates, single delivery, unchanged original namespaces"
