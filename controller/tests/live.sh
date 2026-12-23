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
    rm -f "$dir/topology.json" "$dir/expected" "$dir/observed" "$dir/update.json"
    rm -f "$dir/delivery.json" "$dir/to-child.pcap" "$dir/to-api.pcap"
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
# Reconfigure the server without replacing its namespace or re-sending a delivery.
shop_pid=$(docker exec "$cid" cat /run/santa/shop.pid)
sed 's/"listenPort": 9090/"listenPort": 9091/' "$dir/topology.json" > "$dir/update.json"
edit apply "$dir/update.json"
test "$(docker exec "$cid" cat /run/santa/shop.pid)" = "$shop_pid"
listeners=$(docker exec "$cid" nsenter -t "$shop_pid" -n ss -Hltn)
echo "$listeners" | grep -q '0.0.0.0:9091'
if echo "$listeners" | grep -q '0.0.0.0:9090'; then exit 1; fi
test "$(docker logs "$cid" 2>&1 | grep -c '^delivered child=leo ')" = 1

# Reuse the ID and the same link for a different role. The new router must
# lose the old endpoint's default gateway and forward to the original API.
python3 - "$dir/topology.json" > "$dir/update.json" <<'PY'
import json, sys
with open(sys.argv[1]) as f:
    graph = json.load(f)
del graph["apis"]["shop"]
graph["routers"]["shop"] = {"ipv4Forwarding": False}
graph["children"]["leo"]["target"] = "api"
json.dump(graph, sys.stdout)
PY
edit apply "$dir/update.json"
new_pid=$(docker exec "$cid" cat /run/santa/shop.pid)
test "$new_pid" != "$shop_pid"
test -z "$(docker exec "$cid" nsenter -t "$new_pid" -n ip route show default)"
edit connect upstream shop router
docker exec "$cid" test ! -e /run/santa/captures/leo/delivery.json
sed 's/"ipv4Forwarding": false/"ipv4Forwarding": true/' "$dir/topology.json" > "$dir/update.json"
edit apply "$dir/update.json"
docker exec "$cid" test -s /run/santa/captures/leo/delivery.json
test "$(docker logs "$cid" 2>&1 | grep -c '^delivered child=leo target=api')" = 1
edit remove shop
edit remove leo
test "$(original)" = "$before"
test "$(docker logs "$cid" 2>&1 | grep -c '^delivered child=yuki ')" = 1
test "$(docker logs "$cid" 2>&1 | grep -c '^delivered child=child ')" = 1
echo "OK: live links, role changes, API port, forwarding, single delivery, unchanged original namespaces"

# Model two PoPs, first peering on an IX, then using an IP transit provider.
# Only the two PoPs and server router consume TTL on the first path.
check_delivery() {
    for file in delivery.json to-child.pcap to-api.pcap; do
        docker exec "$cid" cat "/run/santa/captures/$1/$file" > "$dir/$file"
    done
    python3 -c 'import json,sys; assert json.load(open(sys.argv[1]))["hops"] == int(sys.argv[2])' "$dir/delivery.json" "$2"
    python3 tests/verify_capture.py "$dir"
}
edit add switch sw
edit add firewall fw
edit add dns resolver
edit add isp east
edit add isp west
edit add ix exchange
edit add radio tower
edit add splitter split
edit add olt pon
edit add child ada api kite
edit connect server router fw
edit connect inspect fw sw
edit connect names resolver sw
edit connect edge sw east
edit connect east-peer east exchange
edit connect west-peer exchange west
edit connect backhaul west pon
edit connect fiber pon split
edit connect station split tower
edit connect wireless tower ada
check_delivery ada 3
gateway=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["links"]["backhaul"]["a"]["address"])' "$dir/topology.json")
ada_pid=$(docker exec "$cid" cat /run/santa/ada.pid)
docker exec "$cid" nsenter -t "$ada_pid" -n ip route get "$gateway" | grep -q "^$gateway dev eth0 "
docker logs "$cid" 2>&1 | grep -q '^dns server=.* name=api.santa.test '
docker exec "$cid" sh -ec '
    nsenter -t "$(cat /run/santa/fw.pid)" -n nft list table bridge santa | grep -q "counter.*drop"
    for n in sw fw exchange tower split pon; do
        test -z "$(nsenter -t "$(cat /run/santa/$n.pid)" -n ip -4 -o addr show scope global)"
    done'
edit remove exchange
edit add child kai api train
edit connect home kai split
docker exec "$cid" test ! -e /run/santa/captures/kai/delivery.json
edit add transit carrier
edit connect upstream-west west carrier
edit connect upstream-east carrier east
check_delivery kai 4
test "$(original)" = "$before"
echo "OK: DNS, transparent access and firewall, IX, rerouting via transit and verified TTL"
